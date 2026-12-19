use mp_sdk_core::{AuthManager, FileClient, FileManager, StorageBackend};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
use mp_sdk_core::file::ProgressCallback;

#[cfg(not(target_arch = "wasm32"))]
use mp_sdk_core::file::{
    PlatformMediaCompositionProcessor, PlatformMediaCompositionRequest,
    PlatformMediaCompositionResult,
};

async fn test_file_client(app_id: i64) -> FileClient {
    let auth = AuthManager::new("http://127.0.0.1:1".to_string())
        .await
        .expect("auth manager");
    let client = FileClient::new("http://127.0.0.1:1".to_string(), auth)
        .await
        .expect("file client");
    client.set_app_id(app_id);
    client
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
fn assert_composition_output_summary(result: &Value) {
    assert_eq!(result["output"]["rotation_degrees"], 0);
    assert!(
        result["output"]["width"].as_i64().unwrap_or_default() > 0,
        "composition output should expose a positive width: {result}"
    );
    assert!(
        result["output"]["height"].as_i64().unwrap_or_default() > 0,
        "composition output should expose a positive height: {result}"
    );
    assert!(
        result["output"]["duration_ms"].as_i64().unwrap_or_default() > 0,
        "composition output should expose a positive duration_ms: {result}"
    );
    assert!(
        result["output"]["size_bytes"].as_i64().unwrap_or_default() > 0,
        "composition output should expose a positive size_bytes: {result}"
    );
}

fn minimal_composition_request() -> serde_json::Value {
    serde_json::json!({
        "op": "compose",
        "output": {
            "container": "mp4",
            "video_codec": "h264",
            "audio_codec": "aac",
            "resolution_preset": "720p",
            "fps": 30,
            "quality": "medium",
            "orientation_policy": "bake"
        },
        "timeline": {
            "duration_ms": 8000,
            "canvas": { "width": 1280, "height": 720 },
            "tracks": [
                {
                    "id": "main-video",
                    "kind": "video",
                    "source": { "kind": "cached_file", "file_id": "local-video-id" },
                    "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
                    "transform": {
                        "coordinate_space": "normalized",
                        "anchor": { "x": 0.5, "y": 0.5 },
                        "center": { "x": 0.5, "y": 0.5 },
                        "size": { "width": 1.0, "height": 1.0 },
                        "rotation_deg": 0,
                        "scale": 1.0,
                        "opacity": 1.0,
                        "mirrored": false,
                        "z_index": 0
                    }
                }
            ]
        }
    })
}

fn minimal_platform_composition_request() -> serde_json::Value {
    let mut request = minimal_composition_request();
    request["engine_policy"] = serde_json::json!("ForcePlatformNative");
    request
}

fn video_image_overlay_composition_request(
    video_file_id: &str,
    image_file_id: &str,
) -> serde_json::Value {
    let mut request = minimal_composition_request();
    request["engine_policy"] = serde_json::json!("ForceSdkFfmpeg");
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "sticker-image",
            "kind": "image",
            "source": { "kind": "cached_file", "file_id": image_file_id },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "transform": {
                "coordinate_space": "normalized",
                "anchor": { "x": 0.5, "y": 0.5 },
                "center": { "x": 0.72, "y": 0.28 },
                "size": { "width": 0.2, "height": 0.2 },
                "rotation_deg": 30,
                "scale": 1.0,
                "opacity": 0.85,
                "mirrored": false,
                "z_index": 10
            },
            "keyframes": [
                { "at_ms": 0, "center": { "x": 0.3, "y": 0.3 }, "scale": 0.8, "opacity": 0.5, "rotation_deg": 0 },
                { "at_ms": 800, "center": { "x": 0.72, "y": 0.28 }, "scale": 1.2, "opacity": 0.85, "rotation_deg": 30 }
            ]
        }));
    request["timeline"]["tracks"][0]["source"]["file_id"] = serde_json::json!(video_file_id);
    request
}

fn video_webm_overlay_composition_request(
    video_file_id: &str,
    webm_file_id: &str,
) -> serde_json::Value {
    let mut request = minimal_composition_request();
    request["engine_policy"] = serde_json::json!("ForceSdkFfmpeg");
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "animated-webm",
            "kind": "webm",
            "source": { "kind": "cached_file", "file_id": webm_file_id },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "render": { "loop": true, "background": "transparent" },
            "transform": {
                "coordinate_space": "normalized",
                "anchor": { "x": 0.5, "y": 0.5 },
                "center": { "x": 0.3, "y": 0.34 },
                "size": { "width": 0.24, "height": 0.24 },
                "rotation_deg": -20,
                "scale": 1.0,
                "opacity": 0.9,
                "mirrored": false,
                "z_index": 11
            },
            "keyframes": [
                { "at_ms": 0, "center": { "x": 0.25, "y": 0.3 }, "scale": 0.7, "opacity": 0.4, "rotation_deg": -5 },
                { "at_ms": 1000, "center": { "x": 0.3, "y": 0.34 }, "scale": 1.0, "opacity": 0.9, "rotation_deg": -20, "interpolation": "linear" }
            ]
        }));
    request["timeline"]["tracks"][0]["source"]["file_id"] = serde_json::json!(video_file_id);
    request
}

fn video_tgs_overlay_composition_request(
    video_file_id: &str,
    tgs_file_id: &str,
) -> serde_json::Value {
    let mut request = minimal_composition_request();
    request["engine_policy"] = serde_json::json!("ForceSdkFfmpeg");
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "animated-tgs",
            "kind": "tgs",
            "source": { "kind": "cached_file", "file_id": tgs_file_id },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "render": { "loop": true, "background": "transparent" },
            "transform": {
                "coordinate_space": "normalized",
                "anchor": { "x": 0.5, "y": 0.5 },
                "center": { "x": 0.52, "y": 0.36 },
                "size": { "width": 0.28, "height": 0.28 },
                "rotation_deg": 15,
                "scale": 1.0,
                "opacity": 0.95,
                "mirrored": false,
                "z_index": 12
            },
            "keyframes": [
                { "at_ms": 0, "center": { "x": 0.45, "y": 0.3 }, "scale": 0.75, "opacity": 0.5, "rotation_deg": 0 },
                { "at_ms": 1000, "center": { "x": 0.52, "y": 0.36 }, "scale": 1.0, "opacity": 0.95, "rotation_deg": 15, "interpolation": "linear" }
            ]
        }));
    request["timeline"]["tracks"][0]["source"]["file_id"] = serde_json::json!(video_file_id);
    request
}

fn video_multi_overlay_composition_request(
    video_file_id: &str,
    image_file_id: &str,
    webm_file_id: &str,
) -> serde_json::Value {
    let mut request = video_image_overlay_composition_request(video_file_id, image_file_id);
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "animated-webm",
            "kind": "webm",
            "source": { "kind": "cached_file", "file_id": webm_file_id },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "render": { "loop": true, "background": "transparent" },
            "transform": {
                "coordinate_space": "normalized",
                "anchor": { "x": 0.5, "y": 0.5 },
                "center": { "x": 0.3, "y": 0.34 },
                "size": { "width": 0.24, "height": 0.24 },
                "rotation_deg": -20,
                "scale": 1.0,
                "opacity": 0.9,
                "mirrored": false,
                "z_index": 20
            }
        }));
    request
}

#[cfg(not(target_arch = "wasm32"))]
fn platform_composition_request_for_file(file_id: &str) -> serde_json::Value {
    let mut request = minimal_platform_composition_request();
    request["timeline"]["tracks"][0]["source"]["file_id"] = serde_json::json!(file_id);
    request
}

#[cfg(not(target_arch = "wasm32"))]
struct MockCompositionProcessor {
    calls: Mutex<Vec<PlatformMediaCompositionRequest>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl MockCompositionProcessor {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl PlatformMediaCompositionProcessor for MockCompositionProcessor {
    async fn compose_media(
        &self,
        request: PlatformMediaCompositionRequest,
    ) -> mp_sdk_core::SdkResult<PlatformMediaCompositionResult> {
        std::fs::write(&request.output_local_path, b"mock-platform-composition")
            .map_err(|e| mp_sdk_core::SdkError::file_operation(e.to_string()))?;
        self.calls.lock().expect("calls").push(request.clone());
        Ok(PlatformMediaCompositionResult {
            engine: "mock-platform-composition".to_string(),
            output_local_path: request.output_local_path,
            mime_type: Some("video/mp4".to_string()),
            result_json: Some(r#"{"mock":true}"#.to_string()),
        })
    }

    async fn cancel_composition_task(&self, _task_id: &str) -> mp_sdk_core::SdkResult<bool> {
        Ok(true)
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct FailingCompositionProcessor {
    calls: Mutex<Vec<PlatformMediaCompositionRequest>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FailingCompositionProcessor {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl PlatformMediaCompositionProcessor for FailingCompositionProcessor {
    async fn compose_media(
        &self,
        request: PlatformMediaCompositionRequest,
    ) -> mp_sdk_core::SdkResult<PlatformMediaCompositionResult> {
        std::fs::write(&request.output_local_path, b"partial-platform-composition")
            .map_err(|e| mp_sdk_core::SdkError::file_operation(e.to_string()))?;
        self.calls.lock().expect("calls").push(request);
        Err(mp_sdk_core::SdkError::file_operation(
            "mock platform composition failure",
        ))
    }

    async fn cancel_composition_task(&self, _task_id: &str) -> mp_sdk_core::SdkResult<bool> {
        Ok(true)
    }
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[derive(Clone, Default)]
struct CollectingMediaProgress {
    events: Arc<Mutex<Vec<(u64, u64)>>>,
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
impl CollectingMediaProgress {
    fn snapshots(&self) -> Vec<(u64, u64)> {
        self.events.lock().expect("progress events").clone()
    }
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
impl ProgressCallback for CollectingMediaProgress {
    fn on_progress(&self, current: u64, total: u64) {
        self.events
            .lock()
            .expect("progress events")
            .push((current, total));
    }
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
fn single_video_composition_request(file_id: &str) -> serde_json::Value {
    serde_json::json!({
        "op": "compose",
        "engine_policy": "ForceSdkFfmpeg",
        "output": {
            "container": "mp4",
            "video_codec": "h264",
            "audio_codec": "none",
            "resolution_preset": "360p",
            "fps": 30,
            "quality": "medium",
            "orientation_policy": "bake"
        },
        "timeline": {
            "duration_ms": 1000,
            "canvas": { "width": 640, "height": 360 },
            "tracks": [
                {
                    "id": "main-video",
                    "kind": "video",
                    "source": { "kind": "cached_file", "file_id": file_id },
                    "time": { "start_ms": 0, "duration_ms": 1000, "source_start_ms": 0 },
                    "transform": {
                        "coordinate_space": "normalized",
                        "anchor": { "x": 0.5, "y": 0.5 },
                        "center": { "x": 0.5, "y": 0.5 },
                        "size": { "width": 1.0, "height": 1.0 },
                        "rotation_deg": 0,
                        "scale": 1.0,
                        "opacity": 1.0,
                        "mirrored": false,
                        "z_index": 0
                    }
                }
            ]
        }
    })
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
fn demo_single_video_composition_request(
    file_id: &str,
    output_local_path: &std::path::Path,
    resolution_preset: &str,
    quality: &str,
    duration_ms: i64,
) -> serde_json::Value {
    serde_json::json!({
        "op": "compose",
        "engine_policy": "ForceSdkFfmpeg",
        "output": {
            "container": "mp4",
            "video_codec": "h264",
            "audio_codec": "copy",
            "resolution_preset": resolution_preset,
            "fps": 30,
            "quality": quality,
            "orientation_policy": "bake",
            "output_local_path": output_local_path
        },
        "timeline": {
            "duration_ms": duration_ms,
            "canvas": { "width": 1280, "height": 720 },
            "tracks": [
                {
                    "id": "main-video",
                    "kind": "video",
                    "source": { "kind": "cached_file", "file_id": file_id },
                    "time": { "start_ms": 0, "duration_ms": duration_ms, "source_start_ms": 0 },
                    "transform": {
                        "coordinate_space": "normalized",
                        "anchor": { "x": 0.5, "y": 0.5 },
                        "center": { "x": 0.5, "y": 0.5 },
                        "size": { "width": 1.0, "height": 1.0 },
                        "rotation_deg": 0,
                        "scale": 1.0,
                        "opacity": 1.0,
                        "mirrored": false,
                        "z_index": 0
                    }
                }
            ]
        }
    })
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
fn demo_video_audio_composition_request(
    video_file_id: &str,
    audio_file_id: &str,
    output_local_path: &std::path::Path,
    resolution_preset: &str,
    quality: &str,
    duration_ms: i64,
) -> serde_json::Value {
    serde_json::json!({
        "op": "compose",
        "engine_policy": "ForceSdkFfmpeg",
        "output": {
            "container": "mp4",
            "video_codec": "h264",
            "audio_codec": "aac",
            "audio_bitrate": 96000,
            "resolution_preset": resolution_preset,
            "fps": 30,
            "quality": quality,
            "orientation_policy": "bake",
            "output_local_path": output_local_path
        },
        "timeline": {
            "duration_ms": duration_ms,
            "canvas": { "width": 1280, "height": 720 },
            "tracks": [
                {
                    "id": "main-video",
                    "kind": "video",
                    "source": { "kind": "cached_file", "file_id": video_file_id },
                    "time": { "start_ms": 0, "duration_ms": duration_ms, "source_start_ms": 0 },
                    "transform": {
                        "coordinate_space": "normalized",
                        "anchor": { "x": 0.5, "y": 0.5 },
                        "center": { "x": 0.5, "y": 0.5 },
                        "size": { "width": 1.0, "height": 1.0 },
                        "rotation_deg": 0,
                        "scale": 1.0,
                        "opacity": 1.0,
                        "mirrored": false,
                        "z_index": 0
                    }
                },
                {
                    "id": "background-audio",
                    "kind": "audio",
                    "source": { "kind": "cached_file", "file_id": audio_file_id },
                    "time": { "start_ms": 0, "duration_ms": duration_ms, "source_start_ms": 0 },
                    "mix": { "volume": 0.75, "fade_in_ms": 120, "fade_out_ms": 180 }
                }
            ]
        }
    })
}

#[tokio::test]
async fn media_composition_schema_accepts_minimal_timeline_and_reports_engine_gate() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7001).await,
        None,
        Some(StorageBackend::Memory),
        7001,
    )
    .await
    .expect("file manager");

    let task = manager
        .enqueue_media_task_json(&minimal_composition_request().to_string())
        .await
        .expect("enqueue composition task");

    assert_eq!(task.op, "compose");
    assert_eq!(task.status.as_str(), "failed");
    let error = task.error.as_deref().unwrap_or_default();
    assert!(
        error.contains("UnsupportedMediaCompositionEngine")
            || error.contains("CachedFileNotFound")
            || error.contains("source file not found in cache")
            || error.contains("ffmpeg-linked"),
        "composition should pass schema validation and fail at an execution gate, got: {error}"
    );
}

/// A missing advertised media backend is actionable in the task returned by the public API.
#[tokio::test]
async fn should_return_9016_in_the_snapshot_for_unsupported_media() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7003).await,
        None,
        Some(StorageBackend::Memory),
        7003,
    )
    .await
    .unwrap();
    let task = manager
        .enqueue_media_task_json(&minimal_platform_composition_request().to_string())
        .await
        .unwrap();
    assert_eq!(task.status.as_str(), "failed");
    let snapshot: serde_json::Value =
        serde_json::from_str(&manager.get_media_task_json(&task.task_id).await.unwrap()).unwrap();
    assert_eq!(snapshot["error_code"], 9016);
    assert!(snapshot["error"]
        .as_str()
        .unwrap()
        .contains("UnsupportedMediaCompositionEngine"));
}

#[tokio::test]
async fn media_composition_validation_rejects_duplicate_tracks_and_bad_opacity() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7002).await,
        None,
        Some(StorageBackend::Memory),
        7002,
    )
    .await
    .expect("file manager");

    let mut request = minimal_composition_request();
    let first_track = request["timeline"]["tracks"][0].clone();
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(first_track);

    let duplicate = manager
        .enqueue_media_task_json(&request.to_string())
        .await
        .expect("enqueue duplicate track request");
    assert_eq!(duplicate.status.as_str(), "failed");
    assert!(
        duplicate
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("InvalidTimeline"),
        "duplicate track should be an InvalidTimeline error: {:?}",
        duplicate.error
    );

    let mut bad_opacity = minimal_composition_request();
    bad_opacity["timeline"]["tracks"][0]["transform"]["opacity"] = serde_json::json!(1.5);
    let task = manager
        .enqueue_media_task_json(&bad_opacity.to_string())
        .await
        .expect("enqueue bad opacity request");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("opacity"),
        "opacity validation should explain the field: {:?}",
        task.error
    );
}

#[tokio::test]
async fn media_composition_validation_requires_normalized_coordinate_space_and_supported_output() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7003).await,
        None,
        Some(StorageBackend::Memory),
        7003,
    )
    .await
    .expect("file manager");

    let mut bad_space = minimal_composition_request();
    bad_space["timeline"]["tracks"][0]["transform"]["coordinate_space"] =
        serde_json::json!("pixel");
    let task = manager
        .enqueue_media_task_json(&bad_space.to_string())
        .await
        .expect("enqueue bad coordinate request");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("coordinate_space=normalized"),
        "coordinate validation should explain normalized-only support: {:?}",
        task.error
    );

    let mut bad_output = minimal_composition_request();
    bad_output["output"]["container"] = serde_json::json!("mov");
    let task = manager
        .enqueue_media_task_json(&bad_output.to_string())
        .await
        .expect("enqueue bad output request");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("UnsupportedCodec"),
        "unsupported output should be a codec/container gate: {:?}",
        task.error
    );

    let mut bad_resolution = minimal_composition_request();
    bad_resolution["output"]["resolution_preset"] = serde_json::json!("1440p");
    let task = manager
        .enqueue_media_task_json(&bad_resolution.to_string())
        .await
        .expect("enqueue bad resolution preset request");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("output.resolution_preset"),
        "resolution preset validation should explain supported ladder: {:?}",
        task.error
    );

    let mut bad_quality = minimal_composition_request();
    bad_quality["output"]["quality"] = serde_json::json!("ultra");
    let task = manager
        .enqueue_media_task_json(&bad_quality.to_string())
        .await
        .expect("enqueue bad quality request");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("output.quality"),
        "quality validation should explain supported presets: {:?}",
        task.error
    );
}

#[tokio::test]
async fn media_composition_schema_rejects_unsupported_codecs_with_unsupported_codec_error() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7016).await,
        None,
        Some(StorageBackend::Memory),
        7016,
    )
    .await
    .expect("file manager");

    let mut bad_video_codec = minimal_composition_request();
    bad_video_codec["output"]["video_codec"] = serde_json::json!("vp9");
    let task = manager
        .enqueue_media_task_json(&bad_video_codec.to_string())
        .await
        .expect("enqueue bad video codec request");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("UnsupportedCodec"),
        "unsupported video codec should be explicit: {:?}",
        task.error
    );

    let mut bad_audio_codec = minimal_composition_request();
    bad_audio_codec["output"]["audio_codec"] = serde_json::json!("opus");
    let task = manager
        .enqueue_media_task_json(&bad_audio_codec.to_string())
        .await
        .expect("enqueue bad audio codec request");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("UnsupportedCodec"),
        "unsupported audio codec should be explicit: {:?}",
        task.error
    );
}

#[tokio::test]
async fn media_composition_schema_defaults_and_validates_video_orientation() {
    let mut explicit = minimal_composition_request();
    explicit["timeline"]["tracks"][0]["orientation"] = serde_json::json!({
        "mode": "auto",
        "apply_display_matrix": true
    });
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(explicit).expect("media task request");
    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("explicit auto orientation should validate");
    let video = summary.single_video.expect("single video shape");
    assert_eq!(video.orientation.mode, "auto");
    assert!(video.orientation.apply_display_matrix);

    let default_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(minimal_composition_request()).expect("media task request");
    let default_summary = mp_sdk_core::media::composition::validate_request(&default_request)
        .expect("missing orientation should default");
    let default_video = default_summary.single_video.expect("single video shape");
    assert_eq!(default_video.orientation.mode, "auto");
    assert!(default_video.orientation.apply_display_matrix);

    let mut unsupported_mode = minimal_composition_request();
    unsupported_mode["timeline"]["tracks"][0]["orientation"] = serde_json::json!({
        "mode": "ignore",
        "apply_display_matrix": true
    });
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(unsupported_mode).expect("media task request");
    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("unsupported orientation mode must fail");
    assert!(
        error.to_string().contains("orientation.mode must be auto"),
        "orientation mode error should be explicit: {error}"
    );

    let mut disabled_matrix = minimal_composition_request();
    disabled_matrix["timeline"]["tracks"][0]["orientation"] = serde_json::json!({
        "mode": "auto",
        "apply_display_matrix": false
    });
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(disabled_matrix).expect("media task request");
    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("disabled display matrix must fail");
    assert!(
        error
            .to_string()
            .contains("orientation.apply_display_matrix must be true"),
        "display matrix error should be explicit: {error}"
    );
}

#[tokio::test]
async fn media_composition_schema_defaults_and_validates_audio_mix() {
    let mut request = minimal_composition_request();
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "background-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": "audio-file-id" },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "mix": { "volume": 0.5, "fade_in_ms": 250, "fade_out_ms": 400 }
        }));
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(request).expect("media task request");
    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("audio mix should validate");
    let audio = summary.video_with_audio.expect("video+audio shape").audio;
    assert_eq!(audio.volume, 0.5);
    assert_eq!(audio.fade_in_ms, 250);
    assert_eq!(audio.fade_out_ms, 400);

    let mut default_request = minimal_composition_request();
    default_request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "background-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": "audio-file-id" },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 }
        }));
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(default_request).expect("media task request");
    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("missing audio mix should default");
    let audio = summary.video_with_audio.expect("video+audio shape").audio;
    assert_eq!(audio.volume, 1.0);
    assert_eq!(audio.fade_in_ms, 0);
    assert_eq!(audio.fade_out_ms, 0);

    let mut bad_volume = minimal_composition_request();
    bad_volume["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "background-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": "audio-file-id" },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "mix": { "volume": 4.5 }
        }));
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(bad_volume).expect("media task request");
    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("volume above supported range must fail");
    assert!(
        error.to_string().contains("mix.volume must be 0.0..4.0"),
        "audio volume error should be explicit: {error}"
    );

    let mut bad_fade = minimal_composition_request();
    bad_fade["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "background-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": "audio-file-id" },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "mix": { "fade_in_ms": -1 }
        }));
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(bad_fade).expect("media task request");
    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("negative fade must fail");
    assert!(
        error.to_string().contains("mix.fade_in_ms must be >= 0"),
        "audio fade error should be explicit: {error}"
    );
}

#[tokio::test]
async fn media_composition_schema_classifies_video_image_overlay_as_executable_shape() {
    let request = video_image_overlay_composition_request("video-file-id", "image-file-id");
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(request).expect("media task request");

    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("video+image overlay request should validate");

    let overlay = summary
        .video_with_image_overlay
        .expect("video+image overlay shape should be classified");
    assert_eq!(overlay.video.file_id, "video-file-id");
    assert_eq!(overlay.overlay.kind, "image");
    assert_eq!(overlay.overlay.file_id, "image-file-id");
    assert_eq!(overlay.overlay.transform.z_index, 10);
    assert_eq!(overlay.overlay.keyframes.len(), 2);
    assert_eq!(
        summary.source_file_ids,
        vec!["video-file-id", "image-file-id"]
    );
}

#[tokio::test]
async fn media_composition_schema_classifies_video_webm_overlay_as_executable_shape() {
    let request = video_webm_overlay_composition_request("video-file-id", "webm-file-id");
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(request).expect("media task request");

    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("video+webm overlay request should validate");

    let overlay = summary
        .video_with_webm_overlay
        .expect("video+webm overlay shape should be classified");
    assert_eq!(overlay.video.file_id, "video-file-id");
    assert_eq!(overlay.overlay.kind, "webm");
    assert_eq!(overlay.overlay.file_id, "webm-file-id");
    assert_eq!(overlay.overlay.transform.z_index, 11);
    assert_eq!(overlay.overlay.keyframes.len(), 2);
    assert!(overlay.overlay.render_loop);
    assert_eq!(overlay.overlay.render_background, "transparent");
    assert_eq!(
        summary.source_file_ids,
        vec!["video-file-id", "webm-file-id"]
    );
}

#[tokio::test]
async fn media_composition_schema_classifies_video_tgs_overlay_as_executable_shape() {
    let request = video_tgs_overlay_composition_request("video-file-id", "tgs-file-id");
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(request).expect("media task request");

    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("video+tgs overlay request should validate");

    let overlay = summary
        .video_with_tgs_overlay
        .expect("video+tgs overlay shape should be classified");
    assert_eq!(overlay.video.file_id, "video-file-id");
    assert_eq!(overlay.overlay.kind, "tgs");
    assert_eq!(overlay.overlay.file_id, "tgs-file-id");
    assert_eq!(overlay.overlay.transform.z_index, 12);
    assert_eq!(overlay.overlay.keyframes.len(), 2);
    assert!(overlay.overlay.render_loop);
    assert_eq!(overlay.overlay.render_background, "transparent");
    assert_eq!(
        summary.source_file_ids,
        vec!["video-file-id", "tgs-file-id"]
    );
}

#[tokio::test]
async fn media_composition_schema_classifies_multi_overlay_shape_by_z_index() {
    let request =
        video_multi_overlay_composition_request("video-file-id", "image-file-id", "webm-file-id");
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(request).expect("media task request");

    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("video+multi-overlay request should validate");

    let composition = summary
        .video_with_overlays
        .expect("video+multi-overlay shape should be classified");
    assert_eq!(composition.video.file_id, "video-file-id");
    assert_eq!(composition.overlays.len(), 2);
    assert_eq!(composition.overlays[0].kind, "image");
    assert_eq!(composition.overlays[0].transform.z_index, 10);
    assert_eq!(composition.overlays[1].kind, "webm");
    assert_eq!(composition.overlays[1].transform.z_index, 20);
    assert_eq!(
        summary.source_file_ids,
        vec!["video-file-id", "image-file-id", "webm-file-id"]
    );
}

#[tokio::test]
async fn media_composition_schema_validates_audio_mix_policy() {
    let mut request = minimal_composition_request();
    request["output"]["audio_mix_policy"] = serde_json::json!("mix");
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "voice-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": "voice-file-id" },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "mix": { "volume": 0.8, "fade_in_ms": 120, "fade_out_ms": 180 }
        }));
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "music-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": "music-file-id" },
            "time": { "start_ms": 0, "duration_ms": 8000, "source_start_ms": 0 },
            "mix": { "volume": 0.35 }
        }));
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(request).expect("media task request");

    let summary = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect("multi-audio mix request should validate");

    assert_eq!(summary.audio_mix_policy.as_str(), "mix");
    let composition = summary
        .video_with_audio_mix
        .expect("video+audio mix shape should be classified");
    assert_eq!(composition.video.file_id, "local-video-id");
    assert_eq!(composition.audio_tracks.len(), 2);
    assert_eq!(composition.audio_tracks[0].file_id, "voice-file-id");
    assert_eq!(composition.audio_tracks[1].file_id, "music-file-id");

    let mut invalid_policy = minimal_composition_request();
    invalid_policy["output"]["audio_mix_policy"] = serde_json::json!("duck");
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(invalid_policy).expect("media task request");
    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("unsupported audio_mix_policy must fail");
    assert!(
        error
            .to_string()
            .contains("output.audio_mix_policy must be one of none|replace|mix|keep_original"),
        "audio mix policy error should be explicit: {error}"
    );
}

#[tokio::test]
async fn media_composition_schema_rejects_unsupported_animated_overlay_background() {
    let mut request = video_webm_overlay_composition_request("video-file-id", "webm-file-id");
    request["timeline"]["tracks"][1]["render"]["background"] = serde_json::json!("opaque");
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(request).expect("media task request");

    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("opaque animated overlay background must fail");
    assert!(
        error
            .to_string()
            .contains("render.background must be transparent"),
        "background validation should explain transparent-only support: {error}"
    );
}

#[tokio::test]
async fn media_composition_schema_validates_overlay_keyframes() {
    let mut unsorted = video_image_overlay_composition_request("video-file-id", "image-file-id");
    unsorted["timeline"]["tracks"][1]["keyframes"] = serde_json::json!([
        { "at_ms": 1000, "opacity": 0.5 },
        { "at_ms": 500, "opacity": 0.8 }
    ]);
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(unsorted).expect("media task request");
    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("unsorted keyframes must fail");
    assert!(
        error.to_string().contains("sorted by increasing at_ms"),
        "keyframe ordering error should be explicit: {error}"
    );

    let mut bad_opacity = video_webm_overlay_composition_request("video-file-id", "webm-file-id");
    bad_opacity["timeline"]["tracks"][1]["keyframes"][0]["opacity"] = serde_json::json!(1.5);
    let task_request: mp_sdk_core::media::MediaTaskRequest =
        serde_json::from_value(bad_opacity).expect("media task request");
    let error = mp_sdk_core::media::composition::validate_request(&task_request)
        .expect_err("invalid keyframe opacity must fail");
    assert!(
        error.to_string().contains("opacity must be 0.0..1.0"),
        "keyframe opacity error should be explicit: {error}"
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_video_image_overlay_exports_mp4_through_sdk_ffmpeg() {
    let demo_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/demos_video.mov");
    assert!(
        demo_path.is_file(),
        "demo video fixture must exist: {}",
        demo_path.display()
    );
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let overlay_path = temp_dir.path().join("overlay.png");
    {
        use image::ImageEncoder as _;
        let mut rgba = vec![0_u8; 64 * 64 * 4];
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[255, 32, 32, 192]);
        }
        let mut encoded = Vec::new();
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(&rgba, 64, 64, image::ColorType::Rgba8.into())
            .expect("encode overlay png");
        std::fs::write(&overlay_path, encoded).expect("write overlay png");
    }

    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7008).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7008,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should parse");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false) {
        eprintln!("skip composition overlay export: linked FFmpeg has no H.264 encoder");
        return;
    }

    let video_file_id = manager
        .import_local_media_file(
            demo_path.to_string_lossy().as_ref(),
            Some("composition_overlay_video"),
        )
        .await
        .expect("import demo video into SDK cache");
    let image_file_id = manager
        .import_local_media_file(
            overlay_path.to_string_lossy().as_ref(),
            Some("composition_overlay_image"),
        )
        .await
        .expect("import overlay image into SDK cache");

    let task = manager
        .enqueue_media_task_json(
            &video_image_overlay_composition_request(&video_file_id, &image_file_id).to_string(),
        )
        .await
        .expect("enqueue video+image overlay composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "video+image overlay composition should complete: {:?}",
        task.error
    );
    let output_path = task
        .output_local_path
        .as_deref()
        .expect("composition output path");
    assert!(std::path::Path::new(output_path).is_file());
    let result: Value = serde_json::from_str(&task.result_json.expect("composition result json"))
        .expect("composition result parses");
    assert_eq!(result["engine"]["name"], "ffmpeg-linked");
    assert_eq!(result["overlay"]["kind"], "image");
    assert_eq!(result["overlay"]["file_id"], image_file_id);
    assert_composition_output_summary(&result);
    assert_eq!(result["overlay"]["transform"]["z_index"], 10);
    assert_eq!(
        result["overlay"]["transform"]["rotation_deg"].as_f64(),
        Some(30.0)
    );
    assert_eq!(
        result["overlay"]["transform"]["keyframes"]
            .as_array()
            .expect("image keyframes array")
            .len(),
        2
    );
    assert_eq!(
        result["steps"]["overlay"]["overlay"]["keyframe_count"].as_u64(),
        Some(2)
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_video_webm_overlay_exports_mp4_through_sdk_ffmpeg() {
    let demo_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/demos_video.mov");
    let webm_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/WEBM_AgADLT8AAgiT0Uk.webm");
    assert!(
        demo_path.is_file(),
        "demo video fixture must exist: {}",
        demo_path.display()
    );
    if !webm_path.is_file() {
        eprintln!(
            "skip composition webm overlay export: missing {}",
            webm_path.display()
        );
        return;
    }

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7009).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7009,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should parse");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false)
        || !probe["has_vp9_decoder"].as_bool().unwrap_or(false)
    {
        eprintln!("skip composition webm overlay export: linked FFmpeg lacks H.264 encoder or VP9 decoder");
        return;
    }

    let video_file_id = manager
        .import_local_media_file(
            demo_path.to_string_lossy().as_ref(),
            Some("composition_webm_overlay_video"),
        )
        .await
        .expect("import demo video into SDK cache");
    let webm_file_id = manager
        .import_local_media_file(
            webm_path.to_string_lossy().as_ref(),
            Some("composition_webm_overlay_asset"),
        )
        .await
        .expect("import webm overlay into SDK cache");

    let task = manager
        .enqueue_media_task_json(
            &video_webm_overlay_composition_request(&video_file_id, &webm_file_id).to_string(),
        )
        .await
        .expect("enqueue video+webm overlay composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "video+webm overlay composition should complete: {:?}",
        task.error
    );
    let output_path = task
        .output_local_path
        .as_deref()
        .expect("composition output path");
    assert!(std::path::Path::new(output_path).is_file());
    let result: Value = serde_json::from_str(&task.result_json.expect("composition result json"))
        .expect("composition result parses");
    assert_eq!(result["engine"]["name"], "ffmpeg-linked");
    assert_eq!(result["overlay"]["kind"], "webm");
    assert_eq!(result["overlay"]["file_id"], webm_file_id);
    assert_composition_output_summary(&result);
    assert_eq!(result["overlay"]["transform"]["z_index"], 11);
    assert_eq!(
        result["overlay"]["transform"]["rotation_deg"].as_f64(),
        Some(-20.0)
    );
    assert_eq!(
        result["overlay"]["transform"]["keyframes"]
            .as_array()
            .expect("webm keyframes array")
            .len(),
        2
    );
    assert!(
        result["steps"]["overlay"]["overlay"]["frame_count"]
            .as_u64()
            .unwrap_or_default()
            > 0,
        "webm overlay should decode at least one RGBA frame: {result}"
    );
    assert_eq!(
        result["steps"]["overlay"]["overlay"]["keyframe_count"].as_u64(),
        Some(2)
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_video_multi_overlay_exports_mp4_through_sdk_ffmpeg() {
    let demo_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/demos_video.mov");
    let webm_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/WEBM_AgADLT8AAgiT0Uk.webm");
    assert!(
        demo_path.is_file(),
        "demo video fixture must exist: {}",
        demo_path.display()
    );
    if !webm_path.is_file() {
        eprintln!(
            "skip composition multi-overlay export: missing {}",
            webm_path.display()
        );
        return;
    }

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let overlay_path = temp_dir.path().join("overlay.png");
    {
        use image::ImageEncoder as _;
        let mut rgba = vec![0_u8; 64 * 64 * 4];
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[32, 255, 64, 192]);
        }
        let mut encoded = Vec::new();
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(&rgba, 64, 64, image::ColorType::Rgba8.into())
            .expect("encode overlay png");
        std::fs::write(&overlay_path, encoded).expect("write overlay png");
    }

    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7013).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7013,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should parse");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false)
        || !probe["has_vp9_decoder"].as_bool().unwrap_or(false)
    {
        eprintln!(
            "skip composition multi-overlay export: linked FFmpeg lacks H.264 encoder or VP9 decoder"
        );
        return;
    }

    let video_file_id = manager
        .import_local_media_file(
            demo_path.to_string_lossy().as_ref(),
            Some("composition_multi_overlay_video"),
        )
        .await
        .expect("import demo video into SDK cache");
    let image_file_id = manager
        .import_local_media_file(
            overlay_path.to_string_lossy().as_ref(),
            Some("composition_multi_overlay_image"),
        )
        .await
        .expect("import overlay image into SDK cache");
    let webm_file_id = manager
        .import_local_media_file(
            webm_path.to_string_lossy().as_ref(),
            Some("composition_multi_overlay_webm"),
        )
        .await
        .expect("import webm overlay into SDK cache");

    let task = manager
        .enqueue_media_task_json(
            &video_multi_overlay_composition_request(&video_file_id, &image_file_id, &webm_file_id)
                .to_string(),
        )
        .await
        .expect("enqueue video+multi-overlay composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "video+multi-overlay composition should complete: {:?}",
        task.error
    );
    let output_path = task
        .output_local_path
        .as_deref()
        .expect("composition output path");
    assert!(std::path::Path::new(output_path).is_file());
    let result: Value = serde_json::from_str(&task.result_json.expect("composition result json"))
        .expect("composition result parses");
    assert_eq!(result["engine"]["name"], "ffmpeg-linked");
    assert_composition_output_summary(&result);
    let overlays = result["overlays"]
        .as_array()
        .expect("multi-overlay result should expose overlays array");
    assert_eq!(overlays.len(), 2);
    assert_eq!(overlays[0]["kind"], "image");
    assert_eq!(overlays[0]["transform"]["z_index"], 10);
    assert_eq!(overlays[1]["kind"], "webm");
    assert_eq!(overlays[1]["transform"]["z_index"], 20);
    assert_eq!(
        result["steps"]["overlays"]
            .as_array()
            .expect("overlay steps array")
            .len(),
        2
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_keep_original_audio_exports_mp4_through_sdk_ffmpeg() {
    let demo_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/IMG_0798.MOV");
    assert!(
        demo_path.is_file(),
        "demo video fixture must exist: {}",
        demo_path.display()
    );
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7014).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7014,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should parse");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false) {
        eprintln!("skip keep-original audio composition: linked FFmpeg has no H.264 encoder");
        return;
    }

    let video_file_id = manager
        .import_local_media_file(
            demo_path.to_string_lossy().as_ref(),
            Some("composition_keep_original_audio_video"),
        )
        .await
        .expect("import demo video into SDK cache");
    let mut request = single_video_composition_request(&video_file_id);
    request["output"]["audio_codec"] = serde_json::json!("copy");
    request["output"]["audio_mix_policy"] = serde_json::json!("keep_original");

    let task = manager
        .enqueue_media_task_json(&request.to_string())
        .await
        .expect("enqueue keep-original audio composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "keep-original audio composition should complete: {:?}",
        task.error
    );
    let output_path = task
        .output_local_path
        .as_deref()
        .expect("composition output path");
    assert!(std::path::Path::new(output_path).is_file());
    let result: Value = serde_json::from_str(&task.result_json.expect("composition result json"))
        .expect("composition result parses");
    assert_eq!(result["audio"]["policy"], "keep_original");
    assert_eq!(result["transcode"]["audio_codec"], "copy");

    let output_probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": output_path},
            })
            .to_string(),
        )
        .await
        .expect("probe keep-original audio output");
    let output_probe: Value =
        serde_json::from_str(&output_probe_task.result_json.expect("output probe json"))
            .expect("output probe parses");
    assert!(
        output_probe["streams"]
            .as_array()
            .expect("output streams")
            .iter()
            .any(|stream| stream["type"] == "audio"),
        "keep-original audio output should contain an audio stream: {output_probe}"
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_multi_audio_mix_exports_aac_through_sdk_mixer() {
    let demo_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/IMG_0798.MOV");
    let mp3_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/sample-12s.mp3");
    let wav_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/sample-9s.wav");
    if !demo_path.is_file() || !mp3_path.is_file() || !wav_path.is_file() {
        eprintln!("skip multi-audio unsupported test: missing demo media fixture");
        return;
    }
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7015).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7015,
    )
    .await
    .expect("file manager");
    let video_file_id = manager
        .import_local_media_file(
            demo_path.to_string_lossy().as_ref(),
            Some("composition_multi_audio_video"),
        )
        .await
        .expect("import demo video into SDK cache");
    let mp3_file_id = manager
        .import_local_media_file(
            mp3_path.to_string_lossy().as_ref(),
            Some("composition_multi_audio_mp3"),
        )
        .await
        .expect("import mp3 into SDK cache");
    let wav_file_id = manager
        .import_local_media_file(
            wav_path.to_string_lossy().as_ref(),
            Some("composition_multi_audio_wav"),
        )
        .await
        .expect("import wav into SDK cache");
    let mut request = minimal_composition_request();
    request["engine_policy"] = serde_json::json!("ForceSdkFfmpeg");
    request["output"]["audio_codec"] = serde_json::json!("aac");
    request["output"]["audio_mix_policy"] = serde_json::json!("mix");
    request["timeline"]["tracks"][0]["source"]["file_id"] = serde_json::json!(video_file_id);
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "mp3-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": mp3_file_id },
            "time": { "start_ms": 0, "duration_ms": 1000, "source_start_ms": 0 },
            "mix": { "volume": 0.5 }
        }));
    request["timeline"]["tracks"]
        .as_array_mut()
        .expect("tracks array")
        .push(serde_json::json!({
            "id": "wav-audio",
            "kind": "audio",
            "source": { "kind": "cached_file", "file_id": wav_file_id },
            "time": { "start_ms": 0, "duration_ms": 1000, "source_start_ms": 0 },
            "mix": { "volume": 0.5 }
        }));

    let task = manager
        .enqueue_media_task_json(&request.to_string())
        .await
        .expect("enqueue multi-audio composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "multi-audio mix composition should complete: {:?}",
        task.error
    );
    let output_path = task
        .output_local_path
        .as_deref()
        .expect("composition output path");
    assert!(std::path::Path::new(output_path).is_file());
    let result: Value = serde_json::from_str(&task.result_json.expect("composition result json"))
        .expect("composition result parses");
    assert_eq!(result["audio"]["policy"], "mix");
    assert_eq!(
        result["audio"]["tracks"]
            .as_array()
            .expect("audio tracks array")
            .len(),
        2
    );
    assert_eq!(result["steps"]["audio_mix"]["audio_codec"], "pcm_s16le");
    assert_eq!(result["steps"]["audio_encode"]["audio_codec"], "aac");

    let output_probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": output_path},
            })
            .to_string(),
        )
        .await
        .expect("probe multi-audio output");
    let output_probe: Value =
        serde_json::from_str(&output_probe_task.result_json.expect("output probe json"))
            .expect("output probe parses");
    let output_audio = output_probe["streams"]
        .as_array()
        .expect("output streams")
        .iter()
        .find(|stream| stream["type"] == "audio")
        .expect("mixed output should contain audio stream");
    assert_eq!(output_audio["codec_name"], "aac");
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_video_tgs_overlay_requires_rlottie_feature() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let video_path = temp_dir.path().join("source.mp4");
    let tgs_path = temp_dir.path().join("overlay.tgs");
    std::fs::write(&video_path, b"mock-video").expect("write video");
    std::fs::write(&tgs_path, b"mock-tgs").expect("write tgs");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7011).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7011,
    )
    .await
    .expect("file manager");
    let video_file_id = manager
        .import_local_media_file(video_path.to_string_lossy().as_ref(), Some("tgs-video"))
        .await
        .expect("import video");
    let tgs_file_id = manager
        .import_local_media_file(tgs_path.to_string_lossy().as_ref(), Some("tgs-overlay"))
        .await
        .expect("import tgs");

    let task = manager
        .enqueue_media_task_json(
            &video_tgs_overlay_composition_request(&video_file_id, &tgs_file_id).to_string(),
        )
        .await
        .expect("enqueue tgs overlay composition");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("requires ffmpeg-linked and animation-rlottie"),
        "TGS overlay should explain missing rlottie capability: {:?}",
        task.error
    );
}

#[tokio::test]
async fn media_composition_capabilities_and_output_names_are_structured() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7004).await,
        None,
        Some(StorageBackend::Memory),
        7004,
    )
    .await
    .expect("file manager");

    let capabilities: Value = serde_json::from_str(&manager.media_composition_capabilities_json())
        .expect("composition capabilities json");
    assert_eq!(capabilities["schema_version"], 1);
    assert_eq!(capabilities["output"]["default_container"], "mp4");
    assert!(capabilities["engine_policies"]
        .as_array()
        .expect("engine policies")
        .iter()
        .any(|policy| policy == "ForcePlatformNative"));

    let mut seen = std::collections::HashSet::new();
    for _ in 0..1000 {
        let filename = FileManager::generate_media_composition_output_filename("mp4")
            .expect("composition filename");
        assert!(
            filename.ends_with(".mp4"),
            "filename should preserve extension: {filename}"
        );
        let stem = filename.trim_end_matches(".mp4");
        let parts: Vec<&str> = stem.split('_').collect();
        assert_eq!(
            parts.len(),
            2,
            "filename should be timestamp_random: {filename}"
        );
        assert!(
            parts[0].parse::<i64>().is_ok(),
            "timestamp part: {filename}"
        );
        assert!(parts[1].parse::<u64>().is_ok(), "random part: {filename}");
        assert!(
            seen.insert(filename),
            "composition filenames must not collide"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn media_composition_force_platform_native_requires_registered_processor() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7006).await,
        None,
        Some(StorageBackend::Memory),
        7006,
    )
    .await
    .expect("file manager");

    let task = manager
        .enqueue_media_task_json(&minimal_platform_composition_request().to_string())
        .await
        .expect("enqueue platform composition");
    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("platform_media_composition_processor_not_registered"),
        "ForcePlatformNative should require registered processor: {:?}",
        task.error
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn media_composition_force_platform_native_imports_processor_output_to_cache() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let source_path = temp_dir.path().join("source.mp4");
    std::fs::write(&source_path, b"mock-source-video").expect("write source");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7007).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7007,
    )
    .await
    .expect("file manager");
    let processor = Arc::new(MockCompositionProcessor::new());
    manager
        .register_platform_media_composition_processor(processor.clone())
        .await;
    let source_file_id = manager
        .import_local_media_file(source_path.to_string_lossy().as_ref(), Some("source-video"))
        .await
        .expect("import source video");

    let task = manager
        .enqueue_media_task_json(
            &platform_composition_request_for_file(&source_file_id).to_string(),
        )
        .await
        .expect("enqueue platform composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "platform composition should complete: {:?}",
        task.error
    );
    let result: Value = serde_json::from_str(&task.result_json.expect("result json"))
        .expect("platform result parses");
    assert_eq!(result["engine"]["name"], "mock-platform-composition");
    assert_eq!(result["media_kind"], "composition_export");
    let output_file_id = task.output_file_id.expect("output file id");
    let imported = manager
        .probe_cached_file(&output_file_id, None)
        .await
        .expect("probe imported platform output");
    assert!(
        imported.is_some(),
        "platform composition output should be imported into SDK cache"
    );
    assert_eq!(
        processor.calls.lock().expect("calls").len(),
        1,
        "processor should be called once"
    );
    let native_request_json = {
        let calls = processor.calls.lock().expect("calls");
        calls.first().expect("processor call").request_json.clone()
    };
    let native_request: Value =
        serde_json::from_str(&native_request_json).expect("native request parses");
    let source = &native_request["timeline"]["tracks"][0]["source"];
    assert_eq!(source["file_id"], source_file_id);
    assert!(
        source["local_path"]
            .as_str()
            .map(|path| std::path::Path::new(path).is_file())
            .unwrap_or(false),
        "platform request should include source local_path: {source}"
    );
    assert_eq!(source["mime_type"], "video/mp4");
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn media_composition_platform_native_failure_removes_partial_output() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let source_path = temp_dir.path().join("source.mp4");
    std::fs::write(&source_path, b"mock-source-video").expect("write source");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7013).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7013,
    )
    .await
    .expect("file manager");
    let processor = Arc::new(FailingCompositionProcessor::new());
    manager
        .register_platform_media_composition_processor(processor.clone())
        .await;
    let source_file_id = manager
        .import_local_media_file(source_path.to_string_lossy().as_ref(), Some("source-video"))
        .await
        .expect("import source video");
    let output_path = temp_dir.path().join("partial-output.mp4");
    let mut request = platform_composition_request_for_file(&source_file_id);
    request["output"]["output_local_path"] = serde_json::json!(output_path);

    let task = manager
        .enqueue_media_task_json(&request.to_string())
        .await
        .expect("enqueue failing platform composition");

    assert_eq!(task.status.as_str(), "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("mock platform composition failure"),
        "failure should surface native processor error: {:?}",
        task.error
    );
    assert_eq!(
        processor.calls.lock().expect("calls").len(),
        1,
        "processor should be called once"
    );
    assert!(
        !output_path.exists(),
        "failed platform composition must remove partial output: {}",
        output_path.display()
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_single_video_exports_mp4_through_sdk_ffmpeg() {
    let demo_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/demos_video.mov");
    assert!(
        demo_path.is_file(),
        "demo video fixture must exist: {}",
        demo_path.display()
    );
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7005).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7005,
    )
    .await
    .expect("file manager");

    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should parse");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false) {
        eprintln!("skip composition single video export: linked FFmpeg has no H.264 encoder");
        return;
    }

    let imported_file_id = manager
        .import_local_media_file(
            demo_path.to_string_lossy().as_ref(),
            Some("composition_test_video"),
        )
        .await
        .expect("import demo video into SDK cache");

    let task = manager
        .enqueue_media_task_json(&single_video_composition_request(&imported_file_id).to_string())
        .await
        .expect("enqueue composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "single video composition should export through SDK FFmpeg: {:?}",
        task.error
    );
    let output_path = task
        .output_local_path
        .as_deref()
        .expect("composition output path");
    assert!(std::path::Path::new(output_path).is_file());
    let result: Value = serde_json::from_str(&task.result_json.expect("composition result json"))
        .expect("composition result parses");
    assert_eq!(result["engine"]["name"], "ffmpeg-linked");
    assert_eq!(result["output"]["container"], "mp4");
    assert_composition_output_summary(&result);
    assert_eq!(result["media_kind"], "composition_export");
    assert_eq!(result["orientation_policy"], "bake");
    assert_eq!(result["composition_schema_version"], 1);
    assert_eq!(
        result["source_rotation_degrees"][&imported_file_id]
            .as_i64()
            .unwrap_or(-1),
        result["transcode"]["input_rotation_degrees"]
            .as_i64()
            .unwrap_or(-2),
        "composition result should expose source rotation at the top level: {result}"
    );

    let output_probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": output_path},
            })
            .to_string(),
        )
        .await
        .expect("probe composition output");
    assert_eq!(
        output_probe_task.status.as_str(),
        "completed",
        "composition output should be probeable: {:?}",
        output_probe_task.error
    );
    let output_probe: Value =
        serde_json::from_str(&output_probe_task.result_json.expect("output probe json"))
            .expect("output probe parses");
    let output_video = output_probe["streams"]
        .as_array()
        .expect("streams")
        .iter()
        .find(|stream| stream["type"] == "video")
        .expect("video stream");
    assert_eq!(output_video["rotation_degrees"], 0);
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_composition_single_video_reports_encoding_progress() {
    let demo_path = std::path::Path::new("/Volumes/KIOXIA/Mp/demos/IMG_0798.MOV");
    if !demo_path.is_file() {
        eprintln!(
            "skip composition progress test: missing demo fixture {}",
            demo_path.display()
        );
        return;
    }

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7015).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7015,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should parse");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false) {
        eprintln!("skip composition progress test: linked FFmpeg lacks H.264 encoder");
        return;
    }

    let imported_file_id = manager
        .import_local_media_file(
            demo_path.to_string_lossy().as_ref(),
            Some("composition_progress_video"),
        )
        .await
        .expect("import demo video into SDK cache");
    let request = demo_single_video_composition_request(
        &imported_file_id,
        &temp_dir.path().join("progress-output.mp4"),
        "360p",
        "very_low",
        1200,
    );
    let progress = CollectingMediaProgress::default();
    let task = manager
        .enqueue_media_task_json_with_progress(&request.to_string(), Some(progress.clone()))
        .await
        .expect("enqueue composition with progress listener");

    assert_eq!(
        task.status.as_str(),
        "completed",
        "composition should complete before checking progress: {:?}",
        task.error
    );
    let events = progress.snapshots();
    assert_eq!(events.first().copied(), Some((0, 100)));
    assert_eq!(events.last().copied(), Some((100, 100)));
    assert!(
        events
            .iter()
            .any(|(current, total)| *total != 100 || (*current > 0 && *current < 100)),
        "composition should forward FFmpeg encoding progress, got events: {events:?}"
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_composition_video_audio_cancel_removes_temp_and_partial_outputs() {
    let demo_dir = std::path::Path::new("/Volumes/KIOXIA/Mp/demos");
    let video_path = demo_dir.join("IMG_0798.MOV");
    let audio_path = demo_dir.join("sample-12s.mp3");
    if !video_path.is_file() || !audio_path.is_file() {
        eprintln!("skip cancel video+audio composition: missing demo fixtures");
        return;
    }

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let output_path = temp_dir.path().join("cancelled-video-audio.mp4");
    let temp_output_dir = output_path
        .parent()
        .expect("output parent")
        .join(".mp-media-composition-tmp");
    let manager = Arc::new(
        FileManager::new_with_storage_options_and_app_id(
            test_file_client(7014).await,
            Some(
                temp_dir
                    .path()
                    .join("sdk-data")
                    .to_string_lossy()
                    .to_string(),
            ),
            None,
            7014,
        )
        .await
        .expect("file manager"),
    );
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should parse");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false) {
        eprintln!("skip cancel video+audio composition: linked FFmpeg lacks H.264 encoder");
        return;
    }

    let video_file_id = manager
        .import_local_media_file(
            video_path.to_string_lossy().as_ref(),
            Some("cancel_composition_video"),
        )
        .await
        .expect("import video");
    let audio_file_id = manager
        .import_local_media_file(
            audio_path.to_string_lossy().as_ref(),
            Some("cancel_composition_audio"),
        )
        .await
        .expect("import audio");
    let request = demo_video_audio_composition_request(
        &video_file_id,
        &audio_file_id,
        &output_path,
        "1080p",
        "very_high",
        10_000,
    )
    .to_string();

    let worker_manager = Arc::clone(&manager);
    let worker = tokio::spawn(async move {
        worker_manager
            .enqueue_media_task_json(&request)
            .await
            .expect("enqueue cancellable composition")
    });

    let mut running_task_id = None;
    for _ in 0..100 {
        let tasks_json = manager
            .list_media_tasks_json(Some("running"))
            .await
            .expect("list running media tasks");
        let tasks: Vec<Value> = serde_json::from_str(&tasks_json).expect("running tasks json");
        if let Some(task) = tasks
            .iter()
            .find(|task| task["op"].as_str() == Some("compose"))
        {
            running_task_id = task["task_id"].as_str().map(str::to_string);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let running_task_id =
        running_task_id.expect("composition task should be observable as running");

    manager
        .cancel_media_task(&running_task_id)
        .await
        .expect("cancel running composition");
    let task = worker.await.expect("join cancellable composition");
    assert_eq!(task.task_id, running_task_id);
    assert_eq!(task.status.as_str(), "cancelled");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("cancelled"),
        "cancelled task should explain cancellation: {:?}",
        task.error
    );
    assert!(
        !output_path.exists(),
        "cancelled composition should remove partial output: {}",
        output_path.display()
    );
    assert!(
        !temp_output_dir.exists()
            || std::fs::read_dir(&temp_output_dir)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(true),
        "cancelled composition should remove temporary merge files under {}",
        temp_output_dir.display()
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
#[ignore = "writes real demo media outputs to /Volumes/KIOXIA/Mp/demos/media-composition-results"]
async fn real_demo_mov_files_compose_to_demos_results_dir() {
    let demo_dir = std::path::Path::new("/Volumes/KIOXIA/Mp/demos");
    let output_dir = demo_dir.join("media-composition-results");
    std::fs::create_dir_all(&output_dir).expect("create media composition results dir");

    let samples = [
        ("IMG_0797.MOV", 0_i64, "720p", "medium"),
        ("IMG_0798.MOV", 270_i64, "720p", "medium"),
        ("IMG_0799.MOV", 90_i64, "720p", "medium"),
    ];
    for (sample, _, _, _) in samples {
        assert!(
            demo_dir.join(sample).is_file(),
            "real MOV sample must exist: {}",
            demo_dir.join(sample).display()
        );
    }
    for sample in ["sample-12s.mp3", "sample-9s.wav"] {
        assert!(
            demo_dir.join(sample).is_file(),
            "real audio sample must exist: {}",
            demo_dir.join(sample).display()
        );
    }

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(7010).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        None,
        7010,
    )
    .await
    .expect("file manager");
    let ffmpeg_probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("ffmpeg probe json");
    if !ffmpeg_probe["has_h264_encoder"].as_bool().unwrap_or(false) {
        eprintln!("skip real MOV composition fixtures: linked FFmpeg has no H.264 encoder");
        return;
    }

    for (sample, expected_rotation_degrees, resolution_preset, quality) in samples {
        let input_path = demo_dir.join(sample);
        let output_name =
            FileManager::generate_media_composition_output_filename("mp4").expect("output name");
        let output_path = output_dir.join(output_name);
        let result_path = output_path.with_extension("result.json");
        let _ = std::fs::remove_file(&output_path);
        let _ = std::fs::remove_file(&result_path);

        let input_probe_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "probe",
                    "input": {"kind": "local_file", "local_path": input_path},
                })
                .to_string(),
            )
            .await
            .expect("probe demo MOV");
        assert_eq!(
            input_probe_task.status.as_str(),
            "completed",
            "input probe should complete for {sample}: {:?}",
            input_probe_task.error
        );
        let input_probe: Value =
            serde_json::from_str(&input_probe_task.result_json.expect("input probe json"))
                .expect("input probe parses");
        let input_video = input_probe["streams"]
            .as_array()
            .expect("input streams")
            .iter()
            .find(|stream| stream["type"] == "video")
            .expect("input video stream");
        assert_eq!(
            input_video["rotation_degrees"].as_i64().unwrap_or_default(),
            expected_rotation_degrees,
            "input rotation should match normalized display matrix for {sample}: {input_probe}"
        );

        let imported_file_id = manager
            .import_local_media_file(
                input_path.to_string_lossy().as_ref(),
                Some(&format!("composition_demo_{sample}")),
            )
            .await
            .expect("import demo MOV into SDK cache");
        let task = manager
            .enqueue_media_task_json(
                &demo_single_video_composition_request(
                    &imported_file_id,
                    &output_path,
                    resolution_preset,
                    quality,
                    1500,
                )
                .to_string(),
            )
            .await
            .expect("enqueue demo composition");
        assert_eq!(
            task.status.as_str(),
            "completed",
            "demo composition should complete for {sample}: {:?}",
            task.error
        );
        assert_eq!(
            task.output_local_path.as_deref(),
            Some(output_path.to_string_lossy().as_ref()),
            "composition should honor output.output_local_path"
        );
        assert!(output_path.is_file(), "composition output should exist");
        assert!(
            std::fs::metadata(&output_path)
                .expect("output metadata")
                .len()
                > 0,
            "composition output should not be empty"
        );

        let output_probe_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "probe",
                    "input": {"kind": "local_file", "local_path": output_path},
                })
                .to_string(),
            )
            .await
            .expect("probe demo composition output");
        assert_eq!(
            output_probe_task.status.as_str(),
            "completed",
            "composition output should be probeable for {sample}: {:?}",
            output_probe_task.error
        );
        let output_probe: Value =
            serde_json::from_str(&output_probe_task.result_json.expect("output probe json"))
                .expect("output probe parses");
        let output_video = output_probe["streams"]
            .as_array()
            .expect("output streams")
            .iter()
            .find(|stream| stream["type"] == "video")
            .expect("output video stream");
        assert_eq!(
            output_video["rotation_degrees"], 0,
            "composition output should bake rotation for {sample}: {output_probe}"
        );

        let result_json: Value =
            serde_json::from_str(&task.result_json.clone().expect("composition result json"))
                .expect("composition result parses");
        assert_eq!(
            result_json["source_rotation_degrees"][&imported_file_id]
                .as_i64()
                .unwrap_or(-1),
            expected_rotation_degrees,
            "composition result should expose source rotation for {sample}: {result_json}"
        );
        let evidence = serde_json::json!({
            "sample": sample,
            "status": task.status.as_str(),
            "task": task,
            "result": result_json,
            "input_probe": input_probe,
            "output_probe": output_probe,
        });
        std::fs::write(
            &result_path,
            serde_json::to_vec_pretty(&evidence).expect("serialize evidence"),
        )
        .expect("write composition result evidence");
    }

    let audio_samples = [
        ("IMG_0798.MOV", 270_i64, "sample-12s.mp3", "mp3-background"),
        ("IMG_0799.MOV", 90_i64, "sample-9s.wav", "wav-background"),
    ];
    for (video_sample, expected_rotation_degrees, audio_sample, label) in audio_samples {
        let video_path = demo_dir.join(video_sample);
        let audio_path = demo_dir.join(audio_sample);
        let output_name =
            FileManager::generate_media_composition_output_filename("mp4").expect("output name");
        let output_path = output_dir.join(output_name);
        let result_path = output_path.with_extension(format!("{label}.result.json"));
        let _ = std::fs::remove_file(&output_path);
        let _ = std::fs::remove_file(&result_path);

        let video_file_id = manager
            .import_local_media_file(
                video_path.to_string_lossy().as_ref(),
                Some(&format!("composition_demo_{video_sample}_{label}")),
            )
            .await
            .expect("import demo video into SDK cache");
        let audio_file_id = manager
            .import_local_media_file(
                audio_path.to_string_lossy().as_ref(),
                Some(&format!("composition_demo_{audio_sample}_{label}")),
            )
            .await
            .expect("import demo audio into SDK cache");

        let task = manager
            .enqueue_media_task_json(
                &demo_video_audio_composition_request(
                    &video_file_id,
                    &audio_file_id,
                    &output_path,
                    "720p",
                    "medium",
                    2000,
                )
                .to_string(),
            )
            .await
            .expect("enqueue video+audio composition");
        assert_eq!(
            task.status.as_str(),
            "completed",
            "video+audio composition should complete for {label}: {:?}",
            task.error
        );
        assert_eq!(
            task.output_local_path.as_deref(),
            Some(output_path.to_string_lossy().as_ref()),
            "video+audio composition should honor output.output_local_path"
        );
        assert!(output_path.is_file(), "video+audio output should exist");

        let output_probe_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "probe",
                    "input": {"kind": "local_file", "local_path": output_path},
                })
                .to_string(),
            )
            .await
            .expect("probe video+audio composition output");
        assert_eq!(
            output_probe_task.status.as_str(),
            "completed",
            "video+audio output should be probeable for {label}: {:?}",
            output_probe_task.error
        );
        let output_probe: Value =
            serde_json::from_str(&output_probe_task.result_json.expect("output probe json"))
                .expect("output probe parses");
        let streams = output_probe["streams"]
            .as_array()
            .expect("video+audio output streams");
        let output_video = streams
            .iter()
            .find(|stream| stream["type"] == "video")
            .expect("video+audio output video stream");
        let output_audio = streams
            .iter()
            .find(|stream| stream["type"] == "audio")
            .expect("video+audio output audio stream");
        assert_eq!(
            output_video["rotation_degrees"], 0,
            "video+audio output should bake rotation for {label}: {output_probe}"
        );
        assert_eq!(
            output_audio["codec_name"], "aac",
            "video+audio output should contain AAC audio for {label}: {output_probe}"
        );

        let result_json: Value =
            serde_json::from_str(&task.result_json.clone().expect("composition result json"))
                .expect("composition result parses");
        assert_composition_output_summary(&result_json);
        assert_eq!(result_json["audio"]["audio_codec"], "aac");
        assert_eq!(result_json["audio"]["volume"].as_f64(), Some(0.75));
        assert_eq!(result_json["audio"]["fade_in_ms"], 120);
        assert_eq!(result_json["audio"]["fade_out_ms"], 180);
        assert_eq!(result_json["steps"]["audio"]["volume"].as_f64(), Some(0.75));
        assert_eq!(result_json["steps"]["audio"]["fade_in_ms"], 120);
        assert_eq!(result_json["steps"]["audio"]["fade_out_ms"], 180);
        let evidence = serde_json::json!({
            "sample": label,
            "video_sample": video_sample,
            "audio_sample": audio_sample,
            "expected_video_rotation": expected_rotation_degrees,
            "status": task.status.as_str(),
            "task": task,
            "result": result_json,
            "output_probe": output_probe,
        });
        std::fs::write(
            &result_path,
            serde_json::to_vec_pretty(&evidence).expect("serialize evidence"),
        )
        .expect("write video+audio composition result evidence");
    }

    let overlay_png_path = output_dir.join("demo-static-overlay.png");
    {
        use image::ImageEncoder as _;
        let mut rgba = vec![0_u8; 128 * 128 * 4];
        for y in 0..128_usize {
            for x in 0..128_usize {
                let offset = (y * 128 + x) * 4;
                let inside = (16..112).contains(&x) && (16..112).contains(&y);
                rgba[offset..offset + 4].copy_from_slice(if inside {
                    &[255, 48, 48, 208]
                } else {
                    &[255, 255, 255, 96]
                });
            }
        }
        let mut encoded = Vec::new();
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(&rgba, 128, 128, image::ColorType::Rgba8.into())
            .expect("encode demo overlay png");
        std::fs::write(&overlay_png_path, encoded).expect("write demo overlay png");
    }
    let overlay_video_path = demo_dir.join("IMG_0798.MOV");
    let overlay_video_file_id = manager
        .import_local_media_file(
            overlay_video_path.to_string_lossy().as_ref(),
            Some("composition_demo_IMG_0798_overlay_video"),
        )
        .await
        .expect("import overlay demo video");
    let overlay_image_file_id = manager
        .import_local_media_file(
            overlay_png_path.to_string_lossy().as_ref(),
            Some("composition_demo_static_overlay_png"),
        )
        .await
        .expect("import overlay png");
    let output_name = FileManager::generate_media_composition_output_filename("mp4")
        .expect("overlay output name");
    let output_path = output_dir.join(output_name);
    let result_path = output_path.with_extension("image-overlay.result.json");
    let _ = std::fs::remove_file(&output_path);
    let _ = std::fs::remove_file(&result_path);
    let mut overlay_request =
        video_image_overlay_composition_request(&overlay_video_file_id, &overlay_image_file_id);
    overlay_request["output"]["output_local_path"] = serde_json::json!(output_path);
    overlay_request["output"]["resolution_preset"] = serde_json::json!("720p");
    overlay_request["output"]["quality"] = serde_json::json!("medium");
    overlay_request["timeline"]["duration_ms"] = serde_json::json!(2000);
    overlay_request["timeline"]["tracks"][0]["time"]["duration_ms"] = serde_json::json!(2000);
    overlay_request["timeline"]["tracks"][1]["time"]["duration_ms"] = serde_json::json!(2000);
    let task = manager
        .enqueue_media_task_json(&overlay_request.to_string())
        .await
        .expect("enqueue real image overlay composition");
    assert_eq!(
        task.status.as_str(),
        "completed",
        "real image overlay composition should complete: {:?}",
        task.error
    );
    assert_eq!(
        task.output_local_path.as_deref(),
        Some(output_path.to_string_lossy().as_ref()),
        "image overlay composition should honor output.output_local_path"
    );
    assert!(output_path.is_file(), "image overlay output should exist");
    let output_probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": output_path},
            })
            .to_string(),
        )
        .await
        .expect("probe image overlay composition output");
    assert_eq!(
        output_probe_task.status.as_str(),
        "completed",
        "image overlay output should be probeable: {:?}",
        output_probe_task.error
    );
    let output_probe: Value = serde_json::from_str(
        &output_probe_task
            .result_json
            .expect("image overlay probe json"),
    )
    .expect("image overlay probe parses");
    let output_video = output_probe["streams"]
        .as_array()
        .expect("image overlay streams")
        .iter()
        .find(|stream| stream["type"] == "video")
        .expect("image overlay output video stream");
    assert_eq!(
        output_video["rotation_degrees"], 0,
        "image overlay output should bake rotation: {output_probe}"
    );
    let result_json: Value =
        serde_json::from_str(&task.result_json.clone().expect("image overlay result json"))
            .expect("image overlay result parses");
    assert_eq!(result_json["overlay"]["kind"], "image");
    assert_eq!(
        result_json["overlay"]["transform"]["rotation_deg"].as_f64(),
        Some(30.0)
    );
    let evidence = serde_json::json!({
        "sample": "image-overlay",
        "video_sample": "IMG_0798.MOV",
        "overlay_sample": overlay_png_path,
        "status": task.status.as_str(),
        "task": task,
        "result": result_json,
        "output_probe": output_probe,
    });
    std::fs::write(
        &result_path,
        serde_json::to_vec_pretty(&evidence).expect("serialize image overlay evidence"),
    )
    .expect("write image overlay composition result evidence");

    let webm_overlay_path = demo_dir.join("WEBM_AgADLT8AAgiT0Uk.webm");
    if webm_overlay_path.is_file() && ffmpeg_probe["has_vp9_decoder"].as_bool().unwrap_or(false) {
        let webm_video_file_id = manager
            .import_local_media_file(
                overlay_video_path.to_string_lossy().as_ref(),
                Some("composition_demo_IMG_0798_webm_overlay_video"),
            )
            .await
            .expect("import webm overlay demo video");
        let webm_overlay_file_id = manager
            .import_local_media_file(
                webm_overlay_path.to_string_lossy().as_ref(),
                Some("composition_demo_webm_overlay"),
            )
            .await
            .expect("import webm overlay");
        let output_name = FileManager::generate_media_composition_output_filename("mp4")
            .expect("webm overlay output name");
        let output_path = output_dir.join(output_name);
        let result_path = output_path.with_extension("webm-overlay.result.json");
        let _ = std::fs::remove_file(&output_path);
        let _ = std::fs::remove_file(&result_path);
        let mut webm_request =
            video_webm_overlay_composition_request(&webm_video_file_id, &webm_overlay_file_id);
        webm_request["output"]["output_local_path"] = serde_json::json!(output_path);
        webm_request["output"]["resolution_preset"] = serde_json::json!("720p");
        webm_request["output"]["quality"] = serde_json::json!("medium");
        webm_request["timeline"]["duration_ms"] = serde_json::json!(2000);
        webm_request["timeline"]["tracks"][0]["time"]["duration_ms"] = serde_json::json!(2000);
        webm_request["timeline"]["tracks"][1]["time"]["duration_ms"] = serde_json::json!(2000);
        let task = manager
            .enqueue_media_task_json(&webm_request.to_string())
            .await
            .expect("enqueue real webm overlay composition");
        assert_eq!(
            task.status.as_str(),
            "completed",
            "real webm overlay composition should complete: {:?}",
            task.error
        );
        assert!(output_path.is_file(), "webm overlay output should exist");
        let output_probe_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "probe",
                    "input": {"kind": "local_file", "local_path": output_path},
                })
                .to_string(),
            )
            .await
            .expect("probe webm overlay composition output");
        assert_eq!(
            output_probe_task.status.as_str(),
            "completed",
            "webm overlay output should be probeable: {:?}",
            output_probe_task.error
        );
        let output_probe: Value = serde_json::from_str(
            &output_probe_task
                .result_json
                .expect("webm overlay probe json"),
        )
        .expect("webm overlay probe parses");
        let output_video = output_probe["streams"]
            .as_array()
            .expect("webm overlay streams")
            .iter()
            .find(|stream| stream["type"] == "video")
            .expect("webm overlay output video stream");
        assert_eq!(
            output_video["rotation_degrees"], 0,
            "webm overlay output should bake rotation: {output_probe}"
        );
        let result_json: Value =
            serde_json::from_str(&task.result_json.clone().expect("webm overlay result json"))
                .expect("webm overlay result parses");
        assert_eq!(result_json["overlay"]["kind"], "webm");
        assert_eq!(
            result_json["overlay"]["transform"]["rotation_deg"].as_f64(),
            Some(-20.0)
        );
        let evidence = serde_json::json!({
            "sample": "webm-overlay",
            "video_sample": "IMG_0798.MOV",
            "overlay_sample": webm_overlay_path,
            "status": task.status.as_str(),
            "task": task,
            "result": result_json,
            "output_probe": output_probe,
        });
        std::fs::write(
            &result_path,
            serde_json::to_vec_pretty(&evidence).expect("serialize webm overlay evidence"),
        )
        .expect("write webm overlay composition result evidence");
    }
}
