//! `FileManager`: media task / composition helper functions (paths, JSON, WAV mixing).
//!
//! Split out of the single `impl FileManager` block in `file.rs` (Phase 2 refactor, no behavior
//! change).

use super::*;

/// Relays codec progress from a blocking worker to the awaiting task.
#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
struct NativeMediaProgress(tokio::sync::mpsc::Sender<(u64, u64)>);

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
impl ProgressCallback for NativeMediaProgress {
    /// Waits for bounded queue capacity on the codec worker only.
    fn on_progress(&self, current: u64, total: u64) {
        // The caller can abandon progress while a cancelled codec is unwinding.
        let _ = self.0.blocking_send((current, total));
    }
}

/// Owns a media output until the worker can rename it over the final path.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct PendingMediaFile {
    path: Option<PathBuf>,
    runtime: tokio::runtime::Handle,
}

#[cfg(not(target_arch = "wasm32"))]
impl PendingMediaFile {
    /// Reserves a unique sibling name on the same filesystem as the destination.
    pub(super) fn new(destination: &Path) -> Self {
        Self {
            path: Some(destination.with_extension(format!("{}.part", uuid::Uuid::new_v4()))),
            runtime: tokio::runtime::Handle::current(),
        }
    }

    /// Borrows the unpublished path passed to the codec.
    pub(super) fn path(&self) -> &Path {
        self.path.as_deref().expect("media output is still pending")
    }

    /// Replaces the destination with the completed file on the worker.
    pub(super) fn publish(&mut self, destination: &Path) -> SdkResult<()> {
        std::fs::rename(self.path(), destination).map_err(|error| {
            SdkError::file_operation(format!("failed to publish media output: {error}"))
        })?;
        self.path = None;
        Ok(())
    }

    /// Discards a failed or cancelled stage before the worker returns its result.
    pub(super) fn discard_on_worker(&mut self) {
        if let Some(path) = self.path.take() {
            Self::remove(&path);
        }
    }

    /// Removes a pending file and logs unexpected filesystem errors.
    fn remove(path: &Path) {
        if let Err(error) = std::fs::remove_file(path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "failed to remove a partial media output");
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PendingMediaFile {
    /// Discards an abandoned stage off the executor if its waiter is dropped.
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            self.runtime.spawn_blocking(move || Self::remove(&path));
        }
    }
}

impl FileManager {
    /// Encodes a decoded RGBA video frame as a JPEG for a preview or upload cover.
    #[cfg(all(not(target_arch = "wasm32"), any(feature = "ffmpeg-linked", test)))]
    pub(super) fn encode_video_cover_jpeg(
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        quality: u8,
    ) -> SdkResult<Vec<u8>> {
        let image = image::RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| SdkError::file_operation("invalid decoded video frame dimensions"))?;
        let rgb = image::DynamicImage::ImageRgba8(image).into_rgb8();
        let mut encoded = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality)
            .encode(rgb.as_raw(), width, height, image::ColorType::Rgb8.into())
            .map_err(|error| {
                SdkError::file_operation(format!("failed to encode video frame jpeg: {error}"))
            })?;
        Ok(encoded)
    }

    /// Runs native codec work without occupying an async executor thread.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) async fn run_native_media<T: Send + 'static>(
        operation: impl FnOnce() -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        tokio::task::spawn_blocking(operation)
            .await
            .map_err(|error| {
                SdkError::file_operation(format!("native media worker failed: {error}"))
            })?
    }

    /// Runs codec work on the blocking pool and invokes progress on the caller's task.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) async fn run_native_media_with_progress<T: Send + 'static>(
        listener: Option<&dyn ProgressCallback>,
        operation: impl FnOnce(Option<&dyn ProgressCallback>) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        let Some(listener) = listener else {
            return Self::run_native_media(move || operation(None)).await;
        };
        let (send, mut receive) = tokio::sync::mpsc::channel(16);
        let work = Self::run_native_media(move || operation(Some(&NativeMediaProgress(send))));
        let dispatch = async {
            while let Some((current, total)) = receive.recv().await {
                listener.on_progress(current, total);
            }
        };
        let (result, ()) = tokio::join!(work, dispatch);
        result
    }

    /// Resolves media task source.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) async fn resolve_media_task_source(
        &self,
        request: &MediaTaskRequest,
    ) -> SdkResult<(PathBuf, Option<MediaFileCacheRecord>, String)> {
        if let Some(file_id) = request.input_file_id() {
            let entry = self.get_disk_cache_entry(&file_id).await?.ok_or_else(|| {
                SdkError::not_found(format!("source file not found in cache: {file_id}"))
            })?;
            let source_path = PathBuf::from(&entry.local_path);
            if !tokio::fs::try_exists(&source_path).await.unwrap_or(false) {
                return Err(SdkError::not_found(format!(
                    "source cache file missing: {}",
                    source_path.display()
                )));
            }
            return Ok((source_path, Some(entry), file_id));
        }

        if let Some(local_path) = request.input_local_path() {
            let source_path = PathBuf::from(&local_path);
            if !tokio::fs::try_exists(&source_path).await.unwrap_or(false) {
                return Err(SdkError::not_found(format!(
                    "source local media file missing: {}",
                    source_path.display()
                )));
            }
            let source_key = format!(
                "local_{}",
                format!("{:x}", md5::compute(local_path.as_bytes()))
            );
            return Ok((source_path, None, source_key));
        }

        Err(SdkError::invalid_input(
            "video editor tasks require input.kind=cached_file with input.file_id or input.kind=local_file with input.local_path",
        ))
    }

    /// Returns the video editor derivative suffix.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn video_editor_derivative_suffix(&self, op: &str, extension: &str) -> String {
        format!("{}_{}_{}", op, crate::media::now_ms(), extension)
    }

    /// Returns the media thumbnail format.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn media_thumbnail_format(options: &serde_json::Value) -> SdkResult<&'static str> {
        let requested = options
            .get("format")
            .or_else(|| options.get("cover_format"))
            .and_then(|value| value.as_str())
            .unwrap_or("png")
            .trim()
            .to_ascii_lowercase();
        match requested.as_str() {
            "" | "png" => Ok("png"),
            "jpg" | "jpeg" => Ok("jpg"),
            other => Err(SdkError::invalid_input(format!(
                "unsupported thumbnail format: {other}"
            ))),
        }
    }

    /// Returns the media composition output local path.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn media_composition_output_local_path(
        &self,
        requested_output_path: Option<&str>,
        output_filename: &str,
        extension: &str,
    ) -> SdkResult<PathBuf> {
        let extension = extension.trim().trim_start_matches('.');
        if extension.is_empty()
            || !extension
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return Err(SdkError::invalid_input(format!(
                "invalid media composition output extension: {extension}"
            )));
        }
        if let Some(path) = requested_output_path {
            let path = path.trim();
            if path.is_empty() {
                return Err(SdkError::invalid_input(
                    "output.output_local_path cannot be empty when provided",
                ));
            }
            let output_path = PathBuf::from(path);
            if output_path.is_dir() {
                return Err(SdkError::invalid_input(format!(
                    "output.output_local_path must be a file path: {}",
                    output_path.display()
                )));
            }
            if let Some(parent) = output_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        SdkError::file_operation(format!(
                            "failed to create media composition output directory: {e}"
                        ))
                    })?;
                }
            }
            return Ok(output_path);
        }
        let output_path = self
            .disk_cache_dir
            .join("media_compositions")
            .join(output_filename);
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    SdkError::file_operation(format!(
                        "failed to create media composition output directory: {e}"
                    ))
                })?;
            }
        }
        Ok(output_path)
    }

    /// Removes media composition partial output.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remove_media_composition_partial_output(path: &Path) {
        if path.is_file() {
            if let Err(err) = std::fs::remove_file(path) {
                tracing::warn!(
                    "failed to remove partial media composition output {}: {}",
                    path.display(),
                    err
                );
            }
        }
    }

    /// Ensures media task not cancelled.
    pub(super) fn ensure_media_task_not_cancelled(token: &CancellationToken) -> SdkResult<()> {
        if token.is_cancelled() {
            Err(SdkError::OperationCancelled)
        } else {
            Ok(())
        }
    }

    /// Returns the composition source rotation degrees json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_source_rotation_degrees_json(
        video_file_id: &str,
        ffmpeg_result: &serde_json::Value,
    ) -> serde_json::Value {
        let rotation = ffmpeg_result
            .get("input_rotation_degrees")
            .and_then(|value| value.as_i64())
            .unwrap_or(0);
        serde_json::json!({
            video_file_id: rotation,
        })
    }

    /// Returns the composition video orientation json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_video_orientation_json(
        video: &crate::media::composition::CompositionSingleVideo,
    ) -> serde_json::Value {
        serde_json::json!({
            "mode": video.orientation.mode,
            "apply_display_matrix": video.orientation.apply_display_matrix,
        })
    }

    /// Returns the composition output json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_output_json(
        output_file_id: &str,
        local_path: &str,
        summary: &crate::media::composition::CompositionRequestSummary,
        duration_ms: i64,
        ffmpeg_result: &serde_json::Value,
        size_bytes: i64,
    ) -> serde_json::Value {
        serde_json::json!({
            "file_id": output_file_id,
            "local_path": local_path,
            "container": summary.output_container,
            "mime_type": "video/mp4",
            "resolution_preset": summary.resolution_preset.as_deref(),
            "quality": summary.quality.as_deref(),
            "duration_ms": duration_ms,
            "width": ffmpeg_result.get("width").and_then(|value| value.as_i64()),
            "height": ffmpeg_result.get("height").and_then(|value| value.as_i64()),
            "rotation_degrees": 0,
            "size_bytes": size_bytes,
        })
    }

    /// Returns the composition overlay transform json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_overlay_transform_json(
        overlay: &crate::media::composition::CompositionVisualOverlayTrack,
    ) -> serde_json::Value {
        serde_json::json!({
            "center_x": overlay.transform.center_x,
            "center_y": overlay.transform.center_y,
            "width": overlay.transform.width,
            "height": overlay.transform.height,
            "anchor_x": overlay.transform.anchor_x,
            "anchor_y": overlay.transform.anchor_y,
            "rotation_deg": overlay.transform.rotation_deg,
            "scale": overlay.transform.scale,
            "opacity": overlay.transform.opacity,
            "z_index": overlay.transform.z_index,
            "keyframes": Self::composition_overlay_keyframes_json(overlay),
        })
    }

    /// Returns the composition overlay descriptor json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_overlay_descriptor_json(
        overlay: &crate::media::composition::CompositionVisualOverlayTrack,
        ffmpeg_result: &serde_json::Value,
    ) -> serde_json::Value {
        let mut descriptor = serde_json::json!({
            "id": overlay.id,
            "kind": overlay.kind,
            "file_id": overlay.file_id,
            "start_ms": overlay.start_ms,
            "source_start_ms": overlay.source_start_ms,
            "duration_ms": overlay.duration_ms,
            "render": {
                "loop": overlay.render_loop,
                "background": overlay.render_background,
            },
            "transform": Self::composition_overlay_transform_json(overlay),
        });
        if let Some(frame_count) = ffmpeg_result
            .get("overlay")
            .and_then(|value| value.get("frame_count"))
            .and_then(|value| value.as_u64())
        {
            descriptor["frame_count"] = serde_json::json!(frame_count);
        }
        if let Some(frame_duration_ms) = ffmpeg_result
            .get("overlay")
            .and_then(|value| value.get("frame_duration_ms"))
            .and_then(|value| value.as_u64())
        {
            descriptor["frame_duration_ms"] = serde_json::json!(frame_duration_ms);
        }
        descriptor
    }

    /// Returns the composition audio tracks json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_audio_tracks_json(
        audio_tracks: &[crate::media::composition::CompositionAudioTrack],
    ) -> serde_json::Value {
        serde_json::Value::Array(
            audio_tracks
                .iter()
                .map(|track| {
                    serde_json::json!({
                        "file_id": track.file_id,
                        "start_ms": track.start_ms,
                        "source_start_ms": track.source_start_ms,
                        "duration_ms": track.duration_ms,
                        "volume": track.volume,
                        "fade_in_ms": track.fade_in_ms,
                        "fade_out_ms": track.fade_out_ms,
                    })
                })
                .collect(),
        )
    }

    /// Returns the composition video options json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_video_options_json(
        summary: &crate::media::composition::CompositionRequestSummary,
        video: &crate::media::composition::CompositionSingleVideo,
        output_path: &Path,
    ) -> serde_json::Value {
        let mut options = serde_json::json!({
            "container": summary.output_container,
            "video_codec": "h264",
            "audio_codec": "none",
            "start_ms": video.source_start_ms,
            "duration_ms": video.duration_ms.unwrap_or(summary.duration_ms),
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
        options
    }

    /// Mixes composition audio tracks to wav.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn mix_composition_audio_tracks_to_wav(
        decoded_tracks: &[(crate::media::composition::CompositionAudioTrack, PathBuf)],
        output_path: &Path,
        duration_ms: i64,
        cancellation_token: &CancellationToken,
    ) -> SdkResult<serde_json::Value> {
        if decoded_tracks.is_empty() {
            return Err(SdkError::invalid_input(
                "InvalidTimeline: audio mixer requires at least one decoded audio track",
            ));
        }
        let first_wav = Self::read_pcm_s16_wav(&decoded_tracks[0].1)?;
        let sample_rate = first_wav.sample_rate;
        let channels = first_wav.channels;
        let total_samples_per_channel = duration_ms
            .checked_mul(i64::from(sample_rate))
            .and_then(|value| value.checked_div(1000))
            .and_then(|value| usize::try_from(value.max(1)).ok())
            .ok_or_else(|| SdkError::file_operation("audio mix duration overflow"))?;
        let channels_usize = usize::from(channels);
        let total_values = total_samples_per_channel
            .checked_mul(channels_usize)
            .ok_or_else(|| SdkError::file_operation("audio mix buffer overflow"))?;
        let mut mix = vec![0_f32; total_values];
        let mut track_results = Vec::with_capacity(decoded_tracks.len());

        for (index, (track, path)) in decoded_tracks.iter().enumerate() {
            Self::ensure_media_task_not_cancelled(cancellation_token)?;
            let wav = if index == 0 {
                first_wav.clone()
            } else {
                Self::read_pcm_s16_wav(path)?
            };
            if wav.sample_rate != sample_rate || wav.channels != channels {
                return Err(SdkError::file_operation(format!(
                    "UnsupportedMediaCompositionEngine: audio mixer requires matching PCM format; first={sample_rate}Hz/{channels}ch, track {}={}Hz/{}ch",
                    track.file_id, wav.sample_rate, wav.channels
                )));
            }
            let start_sample = track
                .start_ms
                .checked_mul(i64::from(sample_rate))
                .and_then(|value| value.checked_div(1000))
                .and_then(|value| usize::try_from(value.max(0)).ok())
                .ok_or_else(|| SdkError::file_operation("audio track start offset overflow"))?;
            let max_track_samples = track
                .duration_ms
                .unwrap_or(duration_ms)
                .checked_mul(i64::from(sample_rate))
                .and_then(|value| value.checked_div(1000))
                .and_then(|value| usize::try_from(value.max(0)).ok())
                .ok_or_else(|| SdkError::file_operation("audio track duration overflow"))?;
            let source_values = wav.samples.len();
            let source_samples = source_values / channels_usize;
            let samples_to_mix = max_track_samples
                .min(source_samples)
                .min(total_samples_per_channel.saturating_sub(start_sample));
            for sample_index in 0..samples_to_mix {
                let timeline_sample = start_sample + sample_index;
                let gain = Self::composition_audio_gain_for_sample(
                    track,
                    sample_index,
                    max_track_samples,
                    sample_rate,
                );
                for channel in 0..channels_usize {
                    let target_index = timeline_sample
                        .checked_mul(channels_usize)
                        .and_then(|value| value.checked_add(channel))
                        .ok_or_else(|| {
                            SdkError::file_operation("audio mix target index overflow")
                        })?;
                    let source_index = sample_index
                        .checked_mul(channels_usize)
                        .and_then(|value| value.checked_add(channel))
                        .ok_or_else(|| {
                            SdkError::file_operation("audio mix source index overflow")
                        })?;
                    mix[target_index] += f32::from(wav.samples[source_index]) * gain;
                }
            }
            track_results.push(serde_json::json!({
                "file_id": track.file_id,
                "path": path.to_string_lossy(),
                "samples_mixed": samples_to_mix,
                "start_ms": track.start_ms,
                "volume": track.volume,
                "fade_in_ms": track.fade_in_ms,
                "fade_out_ms": track.fade_out_ms,
            }));
        }

        let mixed_samples = mix
            .into_iter()
            .map(|sample| {
                sample
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
            })
            .collect::<Vec<_>>();
        Self::write_pcm_s16_wav(output_path, sample_rate, channels, &mixed_samples)?;
        let metadata = std::fs::metadata(output_path).map_err(|e| {
            SdkError::file_operation(format!(
                "failed to read mixed WAV output metadata {}: {e}",
                output_path.display()
            ))
        })?;
        Ok(serde_json::json!({
            "engine": "sdk-rust-pcm-mixer",
            "audio_codec": "pcm_s16le",
            "container": "wav",
            "sample_rate": sample_rate,
            "channels": channels,
            "duration_ms": duration_ms,
            "tracks": track_results,
            "output": {
                "local_path": output_path.to_string_lossy(),
                "size_bytes": metadata.len(),
            }
        }))
    }

    /// Returns the composition audio gain for sample.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_audio_gain_for_sample(
        track: &crate::media::composition::CompositionAudioTrack,
        sample_index: usize,
        track_samples: usize,
        sample_rate: u32,
    ) -> f32 {
        let mut gain = track.volume;
        let fade_in_samples =
            ((track.fade_in_ms.max(0) as u128) * u128::from(sample_rate) / 1000) as usize;
        if fade_in_samples > 0 && sample_index < fade_in_samples {
            gain *= sample_index as f64 / fade_in_samples as f64;
        }
        let fade_out_samples =
            ((track.fade_out_ms.max(0) as u128) * u128::from(sample_rate) / 1000) as usize;
        if fade_out_samples > 0 && sample_index >= track_samples.saturating_sub(fade_out_samples) {
            let remaining = track_samples.saturating_sub(sample_index);
            gain *= remaining as f64 / fade_out_samples as f64;
        }
        gain.clamp(0.0, 4.0) as f32
    }

    /// Reads pcm s16 wav.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn read_pcm_s16_wav(path: &Path) -> SdkResult<CompositionPcmS16Wav> {
        let bytes = std::fs::read(path).map_err(|e| {
            SdkError::file_operation(format!("failed to read PCM WAV {}: {e}", path.display()))
        })?;
        if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(SdkError::file_operation(format!(
                "unsupported PCM WAV header: {}",
                path.display()
            )));
        }
        let mut cursor = 12_usize;
        let mut channels = None;
        let mut sample_rate = None;
        let mut bits_per_sample = None;
        let mut data_range = None;
        while cursor
            .checked_add(8)
            .map(|end| end <= bytes.len())
            .unwrap_or(false)
        {
            let chunk_id = &bytes[cursor..cursor + 4];
            let chunk_size = u32::from_le_bytes([
                bytes[cursor + 4],
                bytes[cursor + 5],
                bytes[cursor + 6],
                bytes[cursor + 7],
            ]) as usize;
            cursor += 8;
            let chunk_end = cursor
                .checked_add(chunk_size)
                .ok_or_else(|| SdkError::file_operation("PCM WAV chunk size overflow"))?;
            if chunk_end > bytes.len() {
                return Err(SdkError::file_operation(format!(
                    "invalid PCM WAV chunk size in {}",
                    path.display()
                )));
            }
            if chunk_id == b"fmt " {
                if chunk_size < 16 {
                    return Err(SdkError::file_operation("PCM WAV fmt chunk too small"));
                }
                let audio_format = u16::from_le_bytes([bytes[cursor], bytes[cursor + 1]]);
                if audio_format != 1 {
                    return Err(SdkError::file_operation(format!(
                        "unsupported WAV audio format: {audio_format}"
                    )));
                }
                channels = Some(u16::from_le_bytes([bytes[cursor + 2], bytes[cursor + 3]]));
                sample_rate = Some(u32::from_le_bytes([
                    bytes[cursor + 4],
                    bytes[cursor + 5],
                    bytes[cursor + 6],
                    bytes[cursor + 7],
                ]));
                bits_per_sample =
                    Some(u16::from_le_bytes([bytes[cursor + 14], bytes[cursor + 15]]));
            } else if chunk_id == b"data" {
                data_range = Some(cursor..chunk_end);
            }
            cursor = chunk_end + (chunk_size % 2);
        }
        let channels =
            channels.ok_or_else(|| SdkError::file_operation("PCM WAV missing channels"))?;
        let sample_rate =
            sample_rate.ok_or_else(|| SdkError::file_operation("PCM WAV missing sample rate"))?;
        if bits_per_sample != Some(16) {
            return Err(SdkError::file_operation(format!(
                "unsupported PCM WAV bit depth: {:?}",
                bits_per_sample
            )));
        }
        let data_range =
            data_range.ok_or_else(|| SdkError::file_operation("PCM WAV missing data chunk"))?;
        let data = &bytes[data_range];
        if data.len() % 2 != 0 {
            return Err(SdkError::file_operation(
                "PCM WAV data length is not 16-bit aligned",
            ));
        }
        let samples = data
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        Ok(CompositionPcmS16Wav {
            sample_rate,
            channels,
            samples,
        })
    }

    /// Writes pcm s16 wav.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn write_pcm_s16_wav(
        path: &Path,
        sample_rate: u32,
        channels: u16,
        samples: &[i16],
    ) -> SdkResult<()> {
        let mut pcm = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
        let data_len = u32::try_from(pcm.len())
            .map_err(|_| SdkError::file_operation("mixed WAV output is too large"))?;
        let riff_size = 36_u32
            .checked_add(data_len)
            .ok_or_else(|| SdkError::file_operation("mixed WAV RIFF size overflow"))?;
        let byte_rate = sample_rate
            .checked_mul(u32::from(channels))
            .and_then(|value| value.checked_mul(2))
            .ok_or_else(|| SdkError::file_operation("mixed WAV byte rate overflow"))?;
        let block_align = channels
            .checked_mul(2)
            .ok_or_else(|| SdkError::file_operation("mixed WAV block align overflow"))?;
        let mut wav = Vec::with_capacity(44 + pcm.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_size.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.extend_from_slice(&pcm);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                SdkError::file_operation(format!(
                    "failed to create mixed WAV parent directory: {e}"
                ))
            })?;
        }
        std::fs::write(path, wav).map_err(|e| {
            SdkError::file_operation(format!("failed to write mixed WAV {}: {e}", path.display()))
        })
    }

    /// Returns the composition frame duration ms.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_frame_duration_ms(fps: Option<i64>) -> u32 {
        fps.filter(|fps| *fps > 0)
            .and_then(|fps| u32::try_from((1000_i64 / fps).max(1)).ok())
            .unwrap_or(33)
    }

    /// Returns the composition overlay keyframes.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_overlay_keyframes(
        overlay: &crate::media::composition::CompositionVisualOverlayTrack,
    ) -> Vec<crate::media::ffmpeg::OverlayKeyframe> {
        overlay
            .keyframes
            .iter()
            .map(|keyframe| crate::media::ffmpeg::OverlayKeyframe {
                at_ms: keyframe.at_ms,
                center_x: keyframe.center_x,
                center_y: keyframe.center_y,
                scale: keyframe.scale,
                rotation_deg: keyframe.rotation_deg,
                opacity: keyframe.opacity,
                interpolation: keyframe.interpolation.clone(),
            })
            .collect()
    }

    /// Returns the composition overlay keyframes json.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn composition_overlay_keyframes_json(
        overlay: &crate::media::composition::CompositionVisualOverlayTrack,
    ) -> serde_json::Value {
        serde_json::Value::Array(
            overlay
                .keyframes
                .iter()
                .map(|keyframe| {
                    serde_json::json!({
                        "at_ms": keyframe.at_ms,
                        "center": match (keyframe.center_x, keyframe.center_y) {
                            (Some(x), Some(y)) => serde_json::json!({"x": x, "y": y}),
                            _ => serde_json::Value::Null,
                        },
                        "scale": keyframe.scale,
                        "rotation_deg": keyframe.rotation_deg,
                        "opacity": keyframe.opacity,
                        "interpolation": keyframe.interpolation,
                    })
                })
                .collect(),
        )
    }

    /// Returns the media task output local path.
    #[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
    pub(super) fn media_task_output_local_path(
        &self,
        options: &serde_json::Value,
        output_file_id: &str,
        extension: &str,
    ) -> SdkResult<PathBuf> {
        let extension = extension.trim().trim_start_matches('.');
        if extension.is_empty()
            || !extension
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return Err(SdkError::invalid_input(format!(
                "invalid media output extension: {extension}"
            )));
        }
        if let Some(path) = options
            .get("output_local_path")
            .and_then(|value| value.as_str())
        {
            let path = path.trim();
            if path.is_empty() {
                return Err(SdkError::invalid_input(
                    "output_local_path cannot be empty when provided",
                ));
            }
            let output_path = PathBuf::from(path);
            if output_path.is_dir() {
                return Err(SdkError::invalid_input(format!(
                    "output_local_path must be a file path: {}",
                    output_path.display()
                )));
            }
            if let Some(parent) = output_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        SdkError::file_operation(format!(
                            "failed to create media output directory: {e}"
                        ))
                    })?;
                }
            }
            return Ok(output_path);
        }
        Ok(self.disk_cache_dir.join(format!(
            "{}.{}",
            Self::sanitize_file_id(output_file_id),
            extension
        )))
    }

    /// Executes video editor media task.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn execute_video_editor_media_task(
        &self,
        request: &MediaTaskRequest,
        progress_listener: Option<&dyn ProgressCallback>,
        cancellation_token: Option<&CancellationToken>,
    ) -> SdkResult<(String, String, String)> {
        let _ = request;
        let _ = progress_listener;
        let _ = cancellation_token;
        Err(SdkError::file_operation(
            "Web/WASM video editor media tasks require FileManager.register_media_engine in the wasm binding",
        ))
    }
}
