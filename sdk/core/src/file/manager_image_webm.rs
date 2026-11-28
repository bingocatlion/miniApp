//! `FileManager`: cached image crop/compress and WebM frame decoding.
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

impl FileManager {
    /// Crop a cached PNG/JPG image to target size and persist derived metadata.
    ///
    /// Returns local path of cropped file.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn crop_cached_image(
        &self,
        file_id: &str,
        target_width: u32,
        target_height: u32,
    ) -> SdkResult<String> {
        if target_width == 0 || target_height == 0 {
            return Err(SdkError::invalid_input(
                "target width/height must be greater than 0",
            ));
        }
        self.edit_cached_image(file_id, move |cache_dir, file_id, source| {
            Self::prepare_cropped_image(cache_dir, file_id, source, target_width, target_height)
        })
        .await
    }

    /// Runs image file access and codecs on a worker, then publishes bytes and index together.
    #[cfg(not(target_arch = "wasm32"))]
    async fn edit_cached_image(
        &self,
        file_id: &str,
        edit: impl FnOnce(&Path, &str, &MediaFileCacheRecord) -> SdkResult<(MediaFileCacheRecord, Bytes)>
            + Send
            + 'static,
    ) -> SdkResult<String> {
        let source_entry = self.get_disk_cache_entry(file_id).await?.ok_or_else(|| {
            SdkError::not_found(format!("source file not found in cache: {}", file_id))
        })?;
        let file_id = file_id.to_owned();
        let cache_dir = self.disk_cache_dir.clone();
        let (record, encoded) =
            tokio::task::spawn_blocking(move || edit(&cache_dir, &file_id, &source_entry))
                .await
                .map_err(|error| {
                    SdkError::file_operation(format!("native image worker failed: {error}"))
                })??;
        self.write_indexed_disk_cache(&record, encoded).await?;
        Ok(record.local_path)
    }

    /// Produces a center crop and its cache record on the caller's blocking worker.
    #[cfg(not(target_arch = "wasm32"))]
    fn prepare_cropped_image(
        cache_dir: &Path,
        file_id: &str,
        source_entry: &MediaFileCacheRecord,
        target_width: u32,
        target_height: u32,
    ) -> SdkResult<(MediaFileCacheRecord, Bytes)> {
        let source_path = PathBuf::from(&source_entry.local_path);
        if !source_path.exists() {
            return Err(SdkError::not_found(format!(
                "source cache file missing: {}",
                source_path.display()
            )));
        }

        let fmt = match source_entry
            .mime_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "image/png" => image::ImageFormat::Png,
            "image/jpeg" | "image/jpg" => image::ImageFormat::Jpeg,
            _ => {
                return Err(SdkError::file_operation(
                    "crop only supports cached png/jpeg files",
                ))
            }
        };

        let raw = std::fs::read(&source_path).map_err(|e| {
            SdkError::file_operation(format!("failed to read source image from cache: {}", e))
        })?;
        let img = image::load_from_memory_with_format(&raw, fmt).map_err(|e| {
            SdkError::file_operation(format!("failed to decode cached image: {}", e))
        })?;
        let rgb = img.to_rgba8();
        let (src_w, src_h) = rgb.dimensions();
        if src_w == 0 || src_h == 0 {
            return Err(SdkError::file_operation(
                "source image dimensions are invalid",
            ));
        }

        let scale_w = target_width as f32 / src_w as f32;
        let scale_h = target_height as f32 / src_h as f32;
        let scale = scale_w.max(scale_h);
        let resized_w = ((src_w as f32 * scale).round() as u32).max(target_width);
        let resized_h = ((src_h as f32 * scale).round() as u32).max(target_height);

        let resized = image::imageops::resize(
            &rgb,
            resized_w,
            resized_h,
            image::imageops::FilterType::Lanczos3,
        );
        let crop_x = (resized_w - target_width) / 2;
        let crop_y = (resized_h - target_height) / 2;
        let cropped =
            image::imageops::crop_imm(&resized, crop_x, crop_y, target_width, target_height)
                .to_image();

        let derived_id = format!("{}__crop_{}x{}", file_id, target_width, target_height);
        let ext = match fmt {
            image::ImageFormat::Png => "png",
            _ => "jpg",
        };
        let derived_path =
            cache_dir.join(format!("{}.{}", Self::sanitize_file_id(&derived_id), ext));

        let mut encoded = Vec::new();
        match fmt {
            image::ImageFormat::Png => {
                use image::ImageEncoder as _;
                let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
                encoder
                    .write_image(
                        cropped.as_raw(),
                        target_width,
                        target_height,
                        image::ColorType::Rgba8.into(),
                    )
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode png: {}", e))
                    })?;
            }
            _ => {
                let mut encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 90);
                let cropped_rgb = image::DynamicImage::ImageRgba8(cropped.clone()).to_rgb8();
                encoder
                    .encode(
                        cropped_rgb.as_raw(),
                        target_width,
                        target_height,
                        image::ColorType::Rgb8.into(),
                    )
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode jpeg: {}", e))
                    })?;
            }
        }

        let now = chrono::Utc::now().timestamp();
        let derived_record = MediaFileCacheRecord {
            file_id: derived_id.clone(),
            server_file_id: None,
            bucket: source_entry.bucket.clone(),
            domain: "derived_image".to_string(),
            scene_key: Some(format!(
                "crop:{}:{}x{}",
                file_id, target_width, target_height
            )),
            mime_type: Some(match fmt {
                image::ImageFormat::Png => "image/png".to_string(),
                _ => "image/jpeg".to_string(),
            }),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: source_entry.content_type,
            file_size: encoded.len() as i64,
            local_path: derived_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "derived_crop".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        };
        Ok((derived_record, Bytes::from(encoded)))
    }

    /// Compress cached PNG/JPG image and persist derived metadata.
    ///
    /// `quality` range: 1..=100 (larger means better quality).
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn compress_cached_image(&self, file_id: &str, quality: u8) -> SdkResult<String> {
        let quality = quality.clamp(1, 100);
        self.edit_cached_image(file_id, move |cache_dir, file_id, source| {
            Self::prepare_compressed_image(cache_dir, file_id, source, quality)
        })
        .await
    }

    /// Encodes a cached image and prepares its derivative record on a blocking worker.
    #[cfg(not(target_arch = "wasm32"))]
    fn prepare_compressed_image(
        cache_dir: &Path,
        file_id: &str,
        source_entry: &MediaFileCacheRecord,
        quality: u8,
    ) -> SdkResult<(MediaFileCacheRecord, Bytes)> {
        let source_path = PathBuf::from(&source_entry.local_path);
        if !source_path.exists() {
            return Err(SdkError::not_found(format!(
                "source cache file missing: {}",
                source_path.display()
            )));
        }
        let raw = std::fs::read(&source_path).map_err(|e| {
            SdkError::file_operation(format!("failed to read source image from cache: {}", e))
        })?;
        let img = image::load_from_memory(&raw).map_err(|e| {
            SdkError::file_operation(format!("failed to decode cached image: {}", e))
        })?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        if w == 0 || h == 0 {
            return Err(SdkError::file_operation(
                "source image dimensions are invalid",
            ));
        }

        let target_fmt = match source_entry
            .mime_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "image/png" => image::ImageFormat::Png,
            _ => image::ImageFormat::Jpeg,
        };

        let mut encoded = Vec::new();
        match target_fmt {
            image::ImageFormat::Png => {
                use image::ImageEncoder as _;
                // PNG has no quality control; we still re-encode to normalize/compress.
                let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
                encoder
                    .write_image(rgba.as_raw(), w, h, image::ColorType::Rgba8.into())
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode png: {}", e))
                    })?;
            }
            _ => {
                let mut encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality);
                let rgb = image::DynamicImage::ImageRgba8(rgba.clone()).to_rgb8();
                encoder
                    .encode(rgb.as_raw(), w, h, image::ColorType::Rgb8.into())
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode jpeg: {}", e))
                    })?;
            }
        }

        let derived_id = format!("{}__compress_q{}", file_id, quality);
        let ext = if matches!(target_fmt, image::ImageFormat::Png) {
            "png"
        } else {
            "jpg"
        };
        let derived_path =
            cache_dir.join(format!("{}.{}", Self::sanitize_file_id(&derived_id), ext));

        let now = chrono::Utc::now().timestamp();
        let derived_record = MediaFileCacheRecord {
            file_id: derived_id.clone(),
            server_file_id: None,
            bucket: source_entry.bucket.clone(),
            domain: "derived_image".to_string(),
            scene_key: Some(format!("compress:{}:q{}", file_id, quality)),
            mime_type: Some(if matches!(target_fmt, image::ImageFormat::Png) {
                "image/png".to_string()
            } else {
                "image/jpeg".to_string()
            }),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: source_entry.content_type,
            file_size: encoded.len() as i64,
            local_path: derived_path.to_string_lossy().to_string(),
            status: "completed".to_string(),
            source: "derived_compress".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        };
        Ok((derived_record, Bytes::from(encoded)))
    }

    /// Decode a cached VP9 WebM custom emoji to a PNG first frame.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn decode_cached_webm_first_frame_png(&self, file_id: &str) -> SdkResult<String> {
        let file_id = file_id.to_owned();
        self.with_native_cache(move |cache| cache.webm_first_frame_png(&file_id))
            .await
    }

    /// Reuses or decodes and indexes a first frame while the cache worker owns the lock.
    #[cfg(not(target_arch = "wasm32"))]
    fn webm_first_frame_png(&self, file_id: &str) -> SdkResult<String> {
        let source_entry = self.get_disk_cache_entry_sync(file_id)?.ok_or_else(|| {
            SdkError::not_found(format!("source file not found in cache: {}", file_id))
        })?;
        let source_path = PathBuf::from(&source_entry.local_path);
        if !source_path.exists() {
            return Err(SdkError::not_found(format!(
                "source cache file missing: {}",
                source_path.display()
            )));
        }

        let derived_id = format!("{}__webm_first_frame_png", file_id);
        if let Some(existing) = self.get_disk_cache_entry_sync(&derived_id)? {
            let existing_path = PathBuf::from(&existing.local_path);
            if existing_path.exists() {
                return Ok(existing.local_path);
            }
        }

        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            Err(SdkError::file_operation(crate::media::unsupported_message()))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            let derived_path = self
                .disk_cache_dir
                .join(format!("{}.png", Self::sanitize_file_id(&derived_id)));
            crate::media::ffmpeg::decode_webm_first_frame_png(&source_path, &derived_path)?;

            let encoded = std::fs::read(&derived_path).map_err(|e| {
                SdkError::file_operation(format!("failed to read derived first frame: {}", e))
            })?;
            let now = chrono::Utc::now().timestamp();
            let derived_record = MediaFileCacheRecord {
                file_id: derived_id.clone(),
                server_file_id: None,
                bucket: source_entry.bucket.clone(),
                domain: "derived_media".to_string(),
                scene_key: Some(format!("webm_first_frame:{}", file_id)),
                mime_type: Some("image/png".to_string()),
                md5: Some(format!("{:x}", md5::compute(&encoded))),
                encrypt_type: 0,
                encryption_key: None,
                content_type: source_entry.content_type,
                file_size: encoded.len() as i64,
                local_path: derived_path.to_string_lossy().to_string(),
                status: "completed".to_string(),
                source: "derived_webm_first_frame".to_string(),
                created_at: now,
                updated_at: now,
                last_accessed_at: now,
                ..MediaFileCacheRecord::default()
            };
            self.upsert_disk_cache_index_sync(&derived_record)?;
            Ok(derived_record.local_path)
        }
    }

    /// Decode cached VP9 WebM custom emoji to a PNG frame sequence manifest.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn decode_cached_webm_frame_sequence_json(
        &self,
        file_id: &str,
        max_frames: u32,
        fallback_frame_interval_ms: u32,
    ) -> SdkResult<String> {
        let file_id = file_id.to_owned();
        self.with_native_cache(move |cache| {
            cache.webm_frame_sequence_json(&file_id, max_frames, fallback_frame_interval_ms)
        })
        .await
    }

    /// Reads an existing PNG manifest or decodes and indexes the sequence on the cache worker.
    #[cfg(not(target_arch = "wasm32"))]
    fn webm_frame_sequence_json(
        &self,
        file_id: &str,
        max_frames: u32,
        fallback_frame_interval_ms: u32,
    ) -> SdkResult<String> {
        let source_entry = self.get_disk_cache_entry_sync(file_id)?.ok_or_else(|| {
            SdkError::not_found(format!("source file not found in cache: {}", file_id))
        })?;
        let source_path = PathBuf::from(&source_entry.local_path);
        if !source_path.exists() {
            return Err(SdkError::not_found(format!(
                "source cache file missing: {}",
                source_path.display()
            )));
        }

        let derived_id = format!("{}__webm_frame_sequence", file_id);
        let sequence_dir = self
            .disk_cache_dir
            .join(Self::sanitize_file_id(&derived_id));
        let manifest_path = sequence_dir.join("manifest.json");
        if manifest_path.exists() {
            return std::fs::read_to_string(&manifest_path).map_err(|e| {
                SdkError::file_operation(format!("failed to read frame sequence manifest: {}", e))
            });
        }

        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = max_frames;
            let _ = fallback_frame_interval_ms;
            Err(SdkError::file_operation(crate::media::unsupported_message()))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            let (frame_duration_ms, frame_names) = {
                if sequence_dir.exists() {
                    std::fs::remove_dir_all(&sequence_dir).map_err(|e| {
                        SdkError::file_operation(format!(
                            "failed to reset frame sequence directory: {}",
                            e
                        ))
                    })?;
                }
                crate::media::ffmpeg::decode_webm_frame_sequence_pngs(
                    &source_path,
                    &sequence_dir,
                    max_frames.max(1) as usize,
                )?
            };

            let frame_duration_ms = if frame_duration_ms == 0 {
                fallback_frame_interval_ms.max(1)
            } else {
                frame_duration_ms
            };
            let frame_paths = frame_names
                .iter()
                .map(|name| sequence_dir.join(name).to_string_lossy().to_string())
                .collect::<Vec<_>>();
            let manifest = serde_json::json!({
                "file_id": derived_id,
                "source_file_id": file_id,
                "frame_duration_ms": frame_duration_ms,
                "frames": frame_paths,
                "created_at_ms": crate::media::now_ms(),
            });
            let manifest_json = manifest.to_string();
            std::fs::create_dir_all(&sequence_dir).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to create frame sequence directory: {}",
                    e
                ))
            })?;
            std::fs::write(&manifest_path, &manifest_json).map_err(|e| {
                SdkError::file_operation(format!("failed to write frame sequence manifest: {}", e))
            })?;

            let now = chrono::Utc::now().timestamp();
            let derived_record = MediaFileCacheRecord {
                file_id: format!("{}__webm_frame_sequence", file_id),
                server_file_id: None,
                bucket: source_entry.bucket.clone(),
                domain: "derived_media".to_string(),
                scene_key: Some(format!("webm_frame_sequence:{}", file_id)),
                mime_type: Some("application/json".to_string()),
                md5: Some(format!("{:x}", md5::compute(&manifest_json))),
                encrypt_type: 0,
                encryption_key: None,
                content_type: source_entry.content_type,
                file_size: manifest_json.len() as i64,
                local_path: manifest_path.to_string_lossy().to_string(),
                status: "completed".to_string(),
                source: "derived_webm_frame_sequence".to_string(),
                created_at: now,
                updated_at: now,
                last_accessed_at: now,
                ..MediaFileCacheRecord::default()
            };
            self.upsert_disk_cache_index_sync(&derived_record)?;
            Ok(manifest_json)
        }
    }

    /// Decode cached VP9 WebM custom emoji to a raw RGBA frame sequence manifest.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn decode_cached_webm_rgba_frame_sequence_json(
        &self,
        file_id: &str,
        max_frames: u32,
        fallback_frame_interval_ms: u32,
    ) -> SdkResult<String> {
        let file_id = file_id.to_owned();
        self.with_native_cache(move |cache| {
            cache.webm_rgba_frame_sequence_json(&file_id, max_frames, fallback_frame_interval_ms)
        })
        .await
    }

    /// Reads an existing RGBA sequence or builds its frames and manifest on the cache worker.
    #[cfg(not(target_arch = "wasm32"))]
    fn webm_rgba_frame_sequence_json(
        &self,
        file_id: &str,
        max_frames: u32,
        fallback_frame_interval_ms: u32,
    ) -> SdkResult<String> {
        let source_entry = self.get_disk_cache_entry_sync(file_id)?.ok_or_else(|| {
            SdkError::not_found(format!("source file not found in cache: {}", file_id))
        })?;
        let source_path = PathBuf::from(&source_entry.local_path);
        if !source_path.exists() {
            return Err(SdkError::not_found(format!(
                "source cache file missing: {}",
                source_path.display()
            )));
        }

        let derived_id = format!("{}__webm_rgba_frame_sequence", file_id);
        let sequence_dir = self
            .disk_cache_dir
            .join(Self::sanitize_file_id(&derived_id));
        let manifest_path = sequence_dir.join("manifest.json");
        if manifest_path.exists() {
            return std::fs::read_to_string(&manifest_path).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to read rgba frame sequence manifest: {}",
                    e
                ))
            });
        }

        #[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
        {
            let _ = max_frames;
            let _ = fallback_frame_interval_ms;
            Err(SdkError::file_operation(crate::media::unsupported_message()))
        }
        #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
        {
            let (frame_duration_ms, frame_records) = {
                if sequence_dir.exists() {
                    std::fs::remove_dir_all(&sequence_dir).map_err(|e| {
                        SdkError::file_operation(format!(
                            "failed to reset rgba frame sequence directory: {}",
                            e
                        ))
                    })?;
                }
                crate::media::ffmpeg::decode_webm_frame_sequence_rgba(
                    &source_path,
                    &sequence_dir,
                    max_frames.max(1) as usize,
                )?
            };

            let frame_duration_ms = if frame_duration_ms == 0 {
                fallback_frame_interval_ms.max(1)
            } else {
                frame_duration_ms
            };
            let frames = frame_records
                .iter()
                .map(|frame| {
                    serde_json::json!({
                        "path": sequence_dir.join(&frame.filename).to_string_lossy().to_string(),
                        "width": frame.width,
                        "height": frame.height,
                        "byte_count": frame.byte_count,
                    })
                })
                .collect::<Vec<_>>();
            let manifest = serde_json::json!({
                "file_id": derived_id,
                "source_file_id": file_id,
                "format": "rgba8_unpremultiplied",
                "frame_duration_ms": frame_duration_ms,
                "frames": frames,
                "created_at_ms": crate::media::now_ms(),
            });
            let manifest_json = manifest.to_string();
            std::fs::create_dir_all(&sequence_dir).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to create rgba frame sequence directory: {}",
                    e
                ))
            })?;
            std::fs::write(&manifest_path, &manifest_json).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to write rgba frame sequence manifest: {}",
                    e
                ))
            })?;

            let total_bytes = frame_records
                .iter()
                .try_fold(manifest_json.len() as u64, |acc, frame| {
                    acc.checked_add(frame.byte_count as u64)
                })
                .unwrap_or(u64::MAX);
            let now = chrono::Utc::now().timestamp();
            let derived_record = MediaFileCacheRecord {
                file_id: derived_id.clone(),
                server_file_id: None,
                bucket: source_entry.bucket.clone(),
                domain: "derived_media".to_string(),
                scene_key: Some(format!("webm_rgba_frame_sequence:{}", file_id)),
                mime_type: Some("application/vnd.mp.rgba-frame-sequence+json".to_string()),
                md5: Some(format!("{:x}", md5::compute(&manifest_json))),
                encrypt_type: 0,
                encryption_key: None,
                content_type: source_entry.content_type,
                file_size: i64::try_from(total_bytes).unwrap_or(i64::MAX),
                local_path: manifest_path.to_string_lossy().to_string(),
                status: "completed".to_string(),
                source: "derived_webm_rgba_frame_sequence".to_string(),
                created_at: now,
                updated_at: now,
                last_accessed_at: now,
                ..MediaFileCacheRecord::default()
            };
            self.upsert_disk_cache_index_sync(&derived_record)?;
            Ok(manifest_json)
        }
    }

    /// Crops cached image.
    #[cfg(target_arch = "wasm32")]
    pub async fn crop_cached_image(
        &self,
        file_id: &str,
        target_width: u32,
        target_height: u32,
    ) -> SdkResult<String> {
        if target_width == 0 || target_height == 0 {
            return Err(SdkError::invalid_input(
                "target width/height must be greater than 0",
            ));
        }

        let source_entry = self.get_wasm_cache_entry(file_id).await.ok_or_else(|| {
            SdkError::not_found(format!("source file not found in wasm cache: {}", file_id))
        })?;
        let source_payload = self.get_wasm_cache_payload(file_id).await.ok_or_else(|| {
            SdkError::not_found(format!(
                "source payload not found in wasm cache: {}",
                file_id
            ))
        })?;

        let fmt = match source_entry
            .mime_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "image/png" => image::ImageFormat::Png,
            "image/jpeg" | "image/jpg" => image::ImageFormat::Jpeg,
            _ => {
                return Err(SdkError::file_operation(
                    "crop only supports cached png/jpeg files",
                ))
            }
        };

        let img =
            image::load_from_memory_with_format(source_payload.as_ref(), fmt).map_err(|e| {
                SdkError::file_operation(format!("failed to decode cached image: {}", e))
            })?;
        let rgba = img.to_rgba8();
        let (src_w, src_h) = rgba.dimensions();
        if src_w == 0 || src_h == 0 {
            return Err(SdkError::file_operation(
                "source image dimensions are invalid",
            ));
        }

        let scale_w = target_width as f32 / src_w as f32;
        let scale_h = target_height as f32 / src_h as f32;
        let scale = scale_w.max(scale_h);
        let resized_w = ((src_w as f32 * scale).round() as u32).max(target_width);
        let resized_h = ((src_h as f32 * scale).round() as u32).max(target_height);

        let resized = image::imageops::resize(
            &rgba,
            resized_w,
            resized_h,
            image::imageops::FilterType::Lanczos3,
        );
        let crop_x = (resized_w - target_width) / 2;
        let crop_y = (resized_h - target_height) / 2;
        let cropped =
            image::imageops::crop_imm(&resized, crop_x, crop_y, target_width, target_height)
                .to_image();

        let derived_id = format!("{}__crop_{}x{}", file_id, target_width, target_height);
        let mut encoded = Vec::new();
        match fmt {
            image::ImageFormat::Png => {
                use image::ImageEncoder as _;
                let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
                encoder
                    .write_image(
                        cropped.as_raw(),
                        target_width,
                        target_height,
                        image::ColorType::Rgba8.into(),
                    )
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode png: {}", e))
                    })?;
            }
            _ => {
                let mut encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 90);
                let cropped_rgb = image::DynamicImage::ImageRgba8(cropped.clone()).to_rgb8();
                encoder
                    .encode(
                        cropped_rgb.as_raw(),
                        target_width,
                        target_height,
                        image::ColorType::Rgb8.into(),
                    )
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode jpeg: {}", e))
                    })?;
            }
        }

        let now = chrono::Utc::now().timestamp();
        let derived_entry = MediaFileCacheRecord {
            file_id: derived_id.clone(),
            server_file_id: None,
            bucket: source_entry.bucket.clone(),
            domain: "derived_image".to_string(),
            scene_key: Some(format!(
                "crop:{}:{}x{}",
                file_id, target_width, target_height
            )),
            mime_type: Some(match fmt {
                image::ImageFormat::Png => "image/png".to_string(),
                _ => "image/jpeg".to_string(),
            }),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: source_entry.content_type,
            file_size: encoded.len() as i64,
            local_path: format!(
                "wasm://cache/{}.{}",
                derived_id,
                if matches!(fmt, image::ImageFormat::Png) {
                    "png"
                } else {
                    "jpg"
                }
            ),
            status: "completed".to_string(),
            source: "derived_crop".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        };

        self.upsert_wasm_cache_entry(derived_entry.clone()).await;
        self.upsert_wasm_cache_payload(&derived_id, Bytes::from(encoded))
            .await;

        Ok(derived_entry.local_path)
    }

    /// Compresses cached image.
    #[cfg(target_arch = "wasm32")]
    pub async fn compress_cached_image(&self, file_id: &str, quality: u8) -> SdkResult<String> {
        let quality = quality.clamp(1, 100);
        let source_entry = self.get_wasm_cache_entry(file_id).await.ok_or_else(|| {
            SdkError::not_found(format!("source file not found in wasm cache: {}", file_id))
        })?;
        let source_payload = self.get_wasm_cache_payload(file_id).await.ok_or_else(|| {
            SdkError::not_found(format!(
                "source payload not found in wasm cache: {}",
                file_id
            ))
        })?;

        let img = image::load_from_memory(source_payload.as_ref()).map_err(|e| {
            SdkError::file_operation(format!("failed to decode cached image: {}", e))
        })?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        if w == 0 || h == 0 {
            return Err(SdkError::file_operation(
                "source image dimensions are invalid",
            ));
        }

        let target_fmt = match source_entry
            .mime_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "image/png" => image::ImageFormat::Png,
            _ => image::ImageFormat::Jpeg,
        };

        let mut encoded = Vec::new();
        match target_fmt {
            image::ImageFormat::Png => {
                use image::ImageEncoder as _;
                let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
                encoder
                    .write_image(rgba.as_raw(), w, h, image::ColorType::Rgba8.into())
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode png: {}", e))
                    })?;
            }
            _ => {
                let mut encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality);
                let rgb = image::DynamicImage::ImageRgba8(rgba.clone()).to_rgb8();
                encoder
                    .encode(rgb.as_raw(), w, h, image::ColorType::Rgb8.into())
                    .map_err(|e| {
                        SdkError::file_operation(format!("failed to encode jpeg: {}", e))
                    })?;
            }
        }

        let derived_id = format!("{}__compress_q{}", file_id, quality);
        let now = chrono::Utc::now().timestamp();
        let derived_entry = MediaFileCacheRecord {
            file_id: derived_id.clone(),
            server_file_id: None,
            bucket: source_entry.bucket.clone(),
            domain: "derived_image".to_string(),
            scene_key: Some(format!("compress:{}:q{}", file_id, quality)),
            mime_type: Some(if matches!(target_fmt, image::ImageFormat::Png) {
                "image/png".to_string()
            } else {
                "image/jpeg".to_string()
            }),
            md5: Some(format!("{:x}", md5::compute(&encoded))),
            encrypt_type: 0,
            encryption_key: None,
            content_type: source_entry.content_type,
            file_size: encoded.len() as i64,
            local_path: format!(
                "wasm://cache/{}.{}",
                derived_id,
                if matches!(target_fmt, image::ImageFormat::Png) {
                    "png"
                } else {
                    "jpg"
                }
            ),
            status: "completed".to_string(),
            source: "derived_compress".to_string(),
            created_at: now,
            updated_at: now,
            last_accessed_at: now,
            ..MediaFileCacheRecord::default()
        };
        self.upsert_wasm_cache_entry(derived_entry.clone()).await;
        self.upsert_wasm_cache_payload(&derived_id, Bytes::from(encoded))
            .await;
        Ok(derived_entry.local_path)
    }

    /// Decode a cached WebM to a PNG first frame via registered WASM media engine.
    #[cfg(target_arch = "wasm32")]
    pub async fn decode_cached_webm_first_frame_png(&self, _file_id: &str) -> SdkResult<String> {
        Err(SdkError::file_operation(crate::media::unsupported_message()))
    }

    /// Decode a cached WebM to a PNG frame sequence via registered WASM media engine.
    #[cfg(target_arch = "wasm32")]
    pub async fn decode_cached_webm_frame_sequence_json(
        &self,
        _file_id: &str,
        _max_frames: u32,
        _fallback_frame_interval_ms: u32,
    ) -> SdkResult<String> {
        Err(SdkError::file_operation(crate::media::unsupported_message()))
    }

    /// Decode a cached WebM to a raw RGBA frame sequence.
    #[cfg(target_arch = "wasm32")]
    pub async fn decode_cached_webm_rgba_frame_sequence_json(
        &self,
        _file_id: &str,
        _max_frames: u32,
        _fallback_frame_interval_ms: u32,
    ) -> SdkResult<String> {
        Err(SdkError::file_operation(crate::media::unsupported_message()))
    }
}
