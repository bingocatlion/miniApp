use mp_sdk_core::{AuthManager, FileClient, FileManager, StorageBackend};
use serde_json::Value;
use std::sync::Mutex;

static H264_MEDIA_TEST_LOCK: Mutex<()> = Mutex::new(());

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

#[cfg(not(feature = "ffmpeg-linked"))]
#[tokio::test]
async fn media_probe_reports_unlinked_engine_in_default_build() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(42).await,
        None,
        Some(StorageBackend::Memory),
        42,
    )
    .await
    .expect("file manager");

    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should be valid json");
    assert_eq!(probe["linked"], false);
    assert_eq!(probe["engine"], "none");
    assert_eq!(probe["has_vp9_decoder"], false);
}

#[cfg(not(feature = "ffmpeg-linked"))]
#[tokio::test]
async fn media_task_api_records_unsupported_tasks_without_native_ffmpeg() {
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(43).await,
        None,
        Some(StorageBackend::Memory),
        43,
    )
    .await
    .expect("file manager");

    let task = manager
        .enqueue_media_task_json(
            r#"{"op":"probe","input":{"kind":"cached_file","file_id":"missing-video"}}"#,
        )
        .await
        .expect("enqueue media task");
    assert_eq!(task.op, "probe");
    assert_eq!(task.status.as_str(), "failed");
    assert!(task
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("ffmpeg-linked"));

    let loaded: Value = serde_json::from_str(
        &manager
            .get_media_task_json(&task.task_id)
            .await
            .expect("get media task"),
    )
    .expect("task json");
    assert_eq!(loaded["task_id"], task.task_id);
    assert_eq!(loaded["status"], "failed");

    let listed: Value = serde_json::from_str(
        &manager
            .list_media_tasks_json(Some("failed"))
            .await
            .expect("list media tasks"),
    )
    .expect("list json");
    assert_eq!(listed.as_array().expect("array").len(), 1);
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_probe_accepts_local_mov_file_for_editor_import() {
    let demo_path = "/Volumes/KIOXIA/Mp/demos/demos_video.mov";
    assert!(
        std::path::Path::new(demo_path).is_file(),
        "demo video fixture must exist"
    );

    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(44).await,
        None,
        Some(StorageBackend::Memory),
        44,
    )
    .await
    .expect("file manager");

    let task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": demo_path},
            })
            .to_string(),
        )
        .await
        .expect("enqueue probe task");

    assert_eq!(task.status.as_str(), "completed");
    let result_json = task.result_json.expect("probe result json");
    let probe: Value = serde_json::from_str(&result_json).expect("probe json");
    assert_eq!(probe["engine"], "ffmpeg-linked");
    assert!(probe["stream_count"].as_u64().unwrap_or_default() >= 1);
    assert!(
        probe["streams"]
            .as_array()
            .expect("streams array")
            .iter()
            .any(|stream| stream["type"] == "video"),
        "MOV probe should include a video stream: {probe}"
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn media_editor_tasks_do_not_require_ffmpeg_cli_on_native() {
    let _h264_guard = H264_MEDIA_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let demo_path = "/Volumes/KIOXIA/Mp/demos/demos_video.mov";
    assert!(
        std::path::Path::new(demo_path).is_file(),
        "demo video fixture must exist"
    );

    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(45).await,
        None,
        Some(StorageBackend::Memory),
        45,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should be valid json");
    let has_vp9_encoder = probe["has_vp9_encoder"].as_bool().unwrap_or(false);
    let has_libvpx_vp9_encoder = probe["has_libvpx_vp9_encoder"].as_bool().unwrap_or(false);
    assert!(
        probe.get("has_libvpx_vp9_encoder").is_some(),
        "FFmpeg probe should expose libvpx-vp9 encoder availability for WebM packaging gates: {probe}"
    );
    let has_h264_encoder = probe["has_h264_encoder"].as_bool().unwrap_or(false);
    let has_libx264_encoder = probe["has_libx264_encoder"].as_bool().unwrap_or(false);
    let has_h264_videotoolbox_encoder = probe["has_h264_videotoolbox_encoder"]
        .as_bool()
        .unwrap_or(false);
    assert!(
        probe.get("has_h264_videotoolbox_encoder").is_some(),
        "FFmpeg probe should expose named H.264 encoder availability for App feature gating: {probe}"
    );

    for (op, options) in [
        ("transmux", serde_json::json!({"container": "mov"})),
        (
            "trim",
            serde_json::json!({"container": "mov", "duration_ms": 1000}),
        ),
        (
            "trim",
            serde_json::json!({"container": "mov", "start_ms": 500, "duration_ms": 1000}),
        ),
        (
            "transcode",
            serde_json::json!({
                "container": "mov",
                "video_codec": "copy",
                "audio_codec": "copy",
            }),
        ),
        ("export_mp4", serde_json::json!({})),
    ] {
        let task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": op,
                    "input": {"kind": "local_file", "local_path": demo_path},
                    "options": options,
                })
                .to_string(),
            )
            .await
            .unwrap_or_else(|error| panic!("{op} should enqueue: {error}"));

        assert_eq!(
            task.status.as_str(),
            "completed",
            "{op} should run through the linked FFmpeg C API executor: {:?}",
            task.error
        );
        let result_json = task
            .result_json
            .unwrap_or_else(|| panic!("{op} should return media editor result json"));
        let result: Value = serde_json::from_str(&result_json).expect("editor result json");
        assert_eq!(result["engine"], "ffmpeg-linked");
        assert_eq!(result["op"], op);
        assert_ne!(result["engine"], "ffmpeg-cli");
        assert!(result["output"]["size_bytes"].as_u64().unwrap_or_default() > 0);
        if op == "export_mp4" {
            let output_path = result["output"]["local_path"]
                .as_str()
                .expect("export_mp4 output path");
            let mp4 = std::fs::read(output_path).expect("read exported mp4");
            let moov = find_bytes(&mp4, b"moov").expect("exported mp4 should contain moov atom");
            let mdat = find_bytes(&mp4, b"mdat").expect("exported mp4 should contain mdat atom");
            assert!(
                moov < mdat,
                "export_mp4 should enable faststart by writing moov before mdat"
            );
        }
    }

    let export_webm = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "export_webm",
                "input": {"kind": "local_file", "local_path": demo_path},
                "options": {"width": 160, "height": 90, "duration_ms": 1000},
            })
            .to_string(),
        )
        .await
        .expect("export_webm should enqueue");
    if has_vp9_encoder {
        assert!(
            has_libvpx_vp9_encoder,
            "Native export_webm should not be enabled unless the linked libvpx-vp9 encoder is visible: {probe}"
        );
        assert_eq!(
            export_webm.status.as_str(),
            "completed",
            "export_webm should run through linked FFmpeg C API when VP9 encoder is linked: {:?}",
            export_webm.error
        );
        let result_json = export_webm
            .result_json
            .expect("export_webm should return result json");
        let result: Value = serde_json::from_str(&result_json).expect("export_webm result json");
        assert_eq!(result["engine"], "ffmpeg-linked");
        assert_eq!(result["output"]["container"], "webm");
        assert_eq!(result["video_codec"], "vp9");
        assert_eq!(result["selected_video_encoder"], "libvpx-vp9");
    } else {
        assert_eq!(export_webm.status.as_str(), "failed");
        assert!(
            export_webm
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("does not provide requested video encoder: libvpx-vp9"),
            "export_webm should report missing linked libvpx-vp9 encoder without requiring CLI: {:?}",
            export_webm.error
        );
    }

    for (op, options) in [
        (
            "scale",
            serde_json::json!({"width": 160, "height": 90, "duration_ms": 1000}),
        ),
        (
            "transcode",
            serde_json::json!({
                "width": 160,
                "height": 90,
                "duration_ms": 1000,
                "video_codec": "h264",
                "audio_codec": "none",
                "container": "mp4",
            }),
        ),
    ] {
        let task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": op,
                    "input": {"kind": "local_file", "local_path": demo_path},
                    "options": options,
                })
                .to_string(),
            )
            .await
            .unwrap_or_else(|error| panic!("{op} should enqueue: {error}"));

        if has_h264_encoder {
            assert_eq!(
                task.status.as_str(),
                "completed",
                "{op} should run through linked FFmpeg C API when H.264 encoder is linked: {:?}",
                task.error
            );
            let result_json = task
                .result_json
                .unwrap_or_else(|| panic!("{op} should return result json"));
            let result: Value = serde_json::from_str(&result_json).expect("h264 result json");
            assert_eq!(result["engine"], "ffmpeg-linked");
            assert_eq!(result["video_codec"], "h264");
            let selected_video_encoder = result["selected_video_encoder"]
                .as_str()
                .expect("selected video encoder");
            assert!(
                matches!(selected_video_encoder, "h264_videotoolbox" | "libx264" | "h264"),
                "{op} should report the named linked H.264 encoder actually selected, including fallback: {result}"
            );
            if !has_h264_videotoolbox_encoder {
                assert_ne!(selected_video_encoder, "h264_videotoolbox");
            }
            assert_eq!(result["width"], 160);
            assert_eq!(result["height"], 90);
            assert_eq!(result["output"]["container"], "mp4");
            assert!(
                result["output"]["local_path"]
                    .as_str()
                    .expect("h264 output path")
                    .ends_with(".mp4"),
                "{op} should keep the cache file extension aligned with the actual MP4 muxer: {result}"
            );
        } else {
            assert_eq!(task.status.as_str(), "failed");
            assert!(
                task.error
                    .as_deref()
                    .unwrap_or_default()
                    .contains("does not provide an H.264 encoder"),
                "{op} should report missing linked H.264 encoder without requiring CLI: {:?}",
                task.error
            );
        }
    }

    let unsupported_native_scale_container = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "scale",
                "input": {"kind": "local_file", "local_path": demo_path},
                "options": {
                    "width": 160,
                    "height": 90,
                    "duration_ms": 1000,
                    "container": "webm",
                },
            })
            .to_string(),
        )
        .await
        .expect("unsupported scale container should still persist a failed task");
    assert_eq!(unsupported_native_scale_container.status.as_str(), "failed");
    assert!(
        unsupported_native_scale_container
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("requires container=mp4"),
        "Native scale should not silently mux H.264 output into a requested WebM derivative: {:?}",
        unsupported_native_scale_container.error
    );

    let scale_width_only = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "scale",
                "input": {"kind": "local_file", "local_path": demo_path},
                "options": {
                    "width": 160,
                    "duration_ms": 1000,
                },
            })
            .to_string(),
        )
        .await
        .expect("width-only scale should enqueue");
    if has_h264_encoder {
        assert_eq!(
            scale_width_only.status.as_str(),
            "completed",
            "width-only scale should run through linked FFmpeg C API: {:?}",
            scale_width_only.error
        );
        let result_json = scale_width_only
            .result_json
            .expect("width-only scale result json");
        let result: Value = serde_json::from_str(&result_json).expect("width-only scale result");
        assert_eq!(result["width"], 160);
        assert_eq!(
            result["height"], 290,
            "width-only scale should preserve the portrait source aspect ratio by deriving an even height: {result}"
        );
    } else {
        assert_eq!(scale_width_only.status.as_str(), "failed");
    }

    let explicit_libx264 = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "transcode",
                "input": {"kind": "local_file", "local_path": demo_path},
                "options": {
                    "width": 160,
                    "height": 90,
                    "duration_ms": 1000,
                    "video_codec": "libx264",
                    "audio_codec": "none",
                    "container": "mp4",
                },
            })
            .to_string(),
        )
        .await
        .expect("explicit libx264 request should persist a task");
    if has_libx264_encoder {
        assert_eq!(
            explicit_libx264.status.as_str(),
            "completed",
            "explicit libx264 should use the named linked encoder when available: {:?}",
            explicit_libx264.error
        );
        let result_json = explicit_libx264.result_json.expect("libx264 result json");
        let result: Value = serde_json::from_str(&result_json).expect("libx264 result");
        assert_eq!(result["requested_video_encoder"], "libx264");
        assert_eq!(result["selected_video_encoder"], "libx264");
    } else {
        assert_eq!(explicit_libx264.status.as_str(), "failed");
        assert!(
            explicit_libx264
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("does not provide requested video encoder: libx264"),
            "explicit libx264 should not silently fall back to another H.264 encoder: {:?}",
            explicit_libx264.error
        );
    }
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn audio_transcode_tasks_decode_mp3_and_wav_without_ffmpeg_cli() {
    let audio_fixtures = [
        "/Volumes/KIOXIA/Mp/demos/sample-9s.wav",
        "/Volumes/KIOXIA/Mp/demos/sample-12s.mp3",
    ];
    for fixture in audio_fixtures {
        assert!(
            std::path::Path::new(fixture).is_file(),
            "audio fixture must exist: {fixture}"
        );
    }

    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(46).await,
        None,
        Some(StorageBackend::Memory),
        46,
    )
    .await
    .expect("file manager");

    for fixture in audio_fixtures {
        let task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "transcode",
                    "input": {"kind": "local_file", "local_path": fixture},
                    "options": {
                        "container": "wav",
                        "video_codec": "none",
                        "audio_codec": "pcm_s16le",
                        "duration_ms": 1000,
                    },
                })
                .to_string(),
            )
            .await
            .unwrap_or_else(|error| panic!("audio transcode should enqueue: {error}"));

        assert_eq!(
            task.status.as_str(),
            "completed",
            "audio transcode should run through linked FFmpeg C API without FFmpeg CLI: {:?}",
            task.error
        );
        let result_json = task.result_json.expect("audio transcode result json");
        let result: Value = serde_json::from_str(&result_json).expect("audio result json");
        assert_eq!(result["engine"], "ffmpeg-linked");
        assert_eq!(result["op"], "transcode");
        assert_eq!(result["audio_codec"], "pcm_s16le");
        assert_eq!(result["video_codec"], Value::Null);
        assert_eq!(result["output"]["container"], "wav");
        assert_ne!(result["engine"], "ffmpeg-cli");
        assert!(result["samples_written"].as_u64().unwrap_or_default() > 0);

        let output_path = result["output"]["local_path"]
            .as_str()
            .expect("audio output path");
        let wav = std::fs::read(output_path).expect("read transcoded wav");
        assert!(
            wav.starts_with(b"RIFF"),
            "WAV output should start with RIFF"
        );
        assert_eq!(
            &wav[8..12],
            b"WAVE",
            "WAV output should include WAVE signature"
        );
        assert!(
            wav.len() > 44,
            "WAV output should include a header and decoded PCM payload"
        );
    }
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn audio_transcode_can_encode_aac_mp4_without_ffmpeg_cli_runtime() {
    let audio_fixture = "/Volumes/KIOXIA/Mp/demos/sample-9s.wav";
    assert!(
        std::path::Path::new(audio_fixture).is_file(),
        "audio fixture must exist: {audio_fixture}"
    );

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(48).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        Some(StorageBackend::Memory),
        48,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should be valid json");
    let has_aac_encoder = probe["has_aac_encoder"].as_bool().unwrap_or(false);

    let task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "transcode",
                "input": {"kind": "local_file", "local_path": audio_fixture},
                "options": {
                    "container": "mp4",
                    "video_codec": "none",
                    "audio_codec": "aac",
                    "audio_bitrate": 96000,
                    "duration_ms": 1000,
                },
            })
            .to_string(),
        )
        .await
        .expect("AAC audio transcode should enqueue");

    if !has_aac_encoder {
        assert_eq!(task.status.as_str(), "failed");
        assert!(
            task.error
                .as_deref()
                .unwrap_or_default()
                .contains("does not provide an AAC encoder"),
            "missing AAC encoder should be reported without falling back to FFmpeg CLI: {:?}",
            task.error
        );
        return;
    }

    assert_eq!(
        task.status.as_str(),
        "completed",
        "AAC audio transcode should use linked FFmpeg C API: {:?}",
        task.error
    );
    let result_json = task.result_json.expect("AAC result json");
    let result: Value = serde_json::from_str(&result_json).expect("AAC result parses");
    assert_eq!(result["engine"], "ffmpeg-linked");
    assert_eq!(result["op"], "transcode");
    assert_eq!(result["video_codec"], Value::Null);
    assert_eq!(result["audio_codec"], "aac");
    assert_eq!(result["output"]["container"], "mp4");
    assert_ne!(result["engine"], "ffmpeg-cli");
    assert!(result["audio_packets_written"].as_u64().unwrap_or_default() > 0);

    let output_path = result["output"]["local_path"]
        .as_str()
        .expect("AAC output path");
    let probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": output_path},
            })
            .to_string(),
        )
        .await
        .expect("probe AAC output");
    assert_eq!(
        probe_task.status.as_str(),
        "completed",
        "probe of AAC output should complete: {:?}",
        probe_task.error
    );
    let output_probe: Value =
        serde_json::from_str(&probe_task.result_json.expect("AAC output probe json"))
            .expect("AAC output probe parses");
    let streams = output_probe["streams"].as_array().expect("streams array");
    assert!(
        streams
            .iter()
            .any(|stream| stream["type"] == "audio" && stream["codec_name"] == "aac"),
        "AAC transcode output should include AAC audio stream: {output_probe}"
    );
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn video_transcode_normalizes_display_matrix_rotation_without_ffmpeg_cli_runtime() {
    let _h264_guard = H264_MEDIA_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(ffmpeg_bin) = find_ffmpeg_bin() else {
        eprintln!("skip rotation transcode test: ffmpeg CLI not found for fixture generation");
        return;
    };

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let base_path = temp_dir.path().join("rotation-base.mp4");
    let source_path = temp_dir.path().join("rotated-source.mp4");
    let fixture_output = std::process::Command::new(&ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=15:duration=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&base_path)
        .output()
        .expect("run ffmpeg rotated fixture generator");
    assert!(
        fixture_output.status.success(),
        "ffmpeg failed to generate base rotation fixture: {}",
        String::from_utf8_lossy(&fixture_output.stderr)
    );
    let rotation_output = std::process::Command::new(&ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-display_rotation",
            "90",
            "-i",
        ])
        .arg(&base_path)
        .args(["-c", "copy"])
        .arg(&source_path)
        .output()
        .expect("run ffmpeg display matrix fixture generator");
    assert!(
        rotation_output.status.success(),
        "ffmpeg failed to add display matrix rotation: {}",
        String::from_utf8_lossy(&rotation_output.stderr)
    );

    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(48).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        Some(StorageBackend::Memory),
        48,
    )
    .await
    .expect("file manager");

    let source_probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": source_path},
            })
            .to_string(),
        )
        .await
        .expect("probe rotated source");
    assert_eq!(
        source_probe_task.status.as_str(),
        "completed",
        "rotated source probe should complete: {:?}",
        source_probe_task.error
    );
    let source_probe: Value =
        serde_json::from_str(&source_probe_task.result_json.expect("source probe json"))
            .expect("source probe parses");
    let source_video = source_probe["streams"]
        .as_array()
        .expect("source streams array")
        .iter()
        .find(|stream| stream["type"] == "video")
        .expect("source video stream");
    assert_eq!(
        source_video["rotation_degrees"], 270,
        "SDK probe should expose the pixel transform rotation derived from MP4 display matrix using message_media.rs get_rotation semantics: {source_probe}"
    );
    assert_eq!(source_video["display_width"], 180);
    assert_eq!(source_video["display_height"], 320);

    let ffmpeg_probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should be valid json");
    let has_h264_encoder = ffmpeg_probe["has_h264_encoder"].as_bool().unwrap_or(false);

    let task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "transcode",
                "input": {"kind": "local_file", "local_path": source_path},
                "options": {
                    "container": "mp4",
                    "video_codec": "h264",
                    "audio_codec": "none",
                    "duration_ms": 500
                },
            })
            .to_string(),
        )
        .await
        .expect("rotated transcode should enqueue");

    if !has_h264_encoder {
        assert_eq!(task.status.as_str(), "failed");
        assert!(
            task.error
                .as_deref()
                .unwrap_or_default()
                .contains("does not provide an H.264 encoder"),
            "missing H.264 encoder should be reported without falling back to FFmpeg CLI: {:?}",
            task.error
        );
        return;
    }

    assert_eq!(
        task.status.as_str(),
        "completed",
        "rotated video should transcode through linked FFmpeg C API: {:?}",
        task.error
    );
    let result: Value =
        serde_json::from_str(&task.result_json.expect("rotation transcode result json"))
            .expect("rotation transcode result parses");
    assert_eq!(result["engine"], "ffmpeg-linked");
    assert_eq!(result["input_rotation_degrees"], 270);
    assert_eq!(result["rotation_normalized"], true);
    assert_eq!(result["width"], 180);
    assert_eq!(result["height"], 320);

    let output_path = result["output"]["local_path"]
        .as_str()
        .expect("rotation transcode output path");
    let output_probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": output_path},
            })
            .to_string(),
        )
        .await
        .expect("probe rotated output");
    assert_eq!(
        output_probe_task.status.as_str(),
        "completed",
        "rotated output probe should complete: {:?}",
        output_probe_task.error
    );
    let output_probe: Value =
        serde_json::from_str(&output_probe_task.result_json.expect("output probe json"))
            .expect("output probe parses");
    let output_video = output_probe["streams"]
        .as_array()
        .expect("output streams array")
        .iter()
        .find(|stream| stream["type"] == "video")
        .expect("output video stream");
    assert_eq!(output_video["width"], 180);
    assert_eq!(output_video["height"], 320);
    assert_eq!(output_video["rotation_degrees"], 0);
    assert_eq!(output_video["display_width"], 180);
    assert_eq!(output_video["display_height"], 320);
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn video_transcode_h264_can_copy_audio_stream_without_ffmpeg_cli_runtime() {
    let _h264_guard = H264_MEDIA_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(ffmpeg_bin) = find_ffmpeg_bin() else {
        eprintln!("skip A/V transcode test: ffmpeg CLI not found for fixture generation");
        return;
    };

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let source_path = temp_dir.path().join("av-source.mp4");
    let fixture_output = std::process::Command::new(ffmpeg_bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=15:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=44100:duration=2",
            "-shortest",
            "-c:v",
            "mpeg4",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ])
        .arg(&source_path)
        .output()
        .expect("run ffmpeg fixture generator");
    assert!(
        fixture_output.status.success(),
        "ffmpeg failed to generate A/V fixture: {}",
        String::from_utf8_lossy(&fixture_output.stderr)
    );

    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(47).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        Some(StorageBackend::Memory),
        47,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should be valid json");
    let has_h264_encoder = probe["has_h264_encoder"].as_bool().unwrap_or(false);

    let task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "transcode",
                "input": {"kind": "local_file", "local_path": source_path},
                "options": {
                    "container": "mp4",
                    "video_codec": "h264",
                    "audio_codec": "copy",
                    "width": 160,
                    "height": 90,
                    "duration_ms": 1000,
                    "is_min_bitrate_check_enabled": false,
                },
            })
            .to_string(),
        )
        .await
        .expect("A/V transcode should enqueue");

    if !has_h264_encoder {
        assert_eq!(task.status.as_str(), "failed");
        assert!(
            task.error
                .as_deref()
                .unwrap_or_default()
                .contains("does not provide an H.264 encoder"),
            "missing H.264 encoder should be reported without falling back to FFmpeg CLI: {:?}",
            task.error
        );
        return;
    }

    assert_eq!(
        task.status.as_str(),
        "completed",
        "A/V transcode should encode video and copy audio through linked FFmpeg C API: {:?}",
        task.error
    );
    let result_json = task.result_json.expect("A/V transcode result json");
    let result: Value = serde_json::from_str(&result_json).expect("A/V transcode result");
    assert_eq!(result["engine"], "ffmpeg-linked");
    assert_eq!(result["video_codec"], "h264");
    assert_eq!(result["audio_codec"], "copy");
    assert_ne!(result["engine"], "ffmpeg-cli");
    assert!(result["frames_encoded"].as_u64().unwrap_or_default() > 0);
    assert!(result["audio_packets_written"].as_u64().unwrap_or_default() > 0);

    let output_path = result["output"]["local_path"]
        .as_str()
        .expect("A/V transcode output path");
    let probe_task = manager
        .enqueue_media_task_json(
            &serde_json::json!({
                "op": "probe",
                "input": {"kind": "local_file", "local_path": output_path},
            })
            .to_string(),
        )
        .await
        .expect("probe transcoded A/V output");
    assert_eq!(
        probe_task.status.as_str(),
        "completed",
        "probe of transcoded A/V output should complete: {:?}",
        probe_task.error
    );
    let output_probe: Value =
        serde_json::from_str(&probe_task.result_json.expect("output probe json"))
            .expect("output probe parses");
    let streams = output_probe["streams"].as_array().expect("streams array");
    assert!(
        streams.iter().any(|stream| stream["type"] == "video"
            && matches!(stream["codec_name"].as_str(), Some("h264"))),
        "transcoded output should include H.264 video stream: {output_probe}"
    );
    assert!(
        streams
            .iter()
            .any(|stream| stream["type"] == "audio" && stream["codec_name"] == "aac"),
        "transcoded output should preserve copied AAC audio stream: {output_probe}"
    );
    let video_duration_ms = streams
        .iter()
        .find(|stream| stream["type"] == "video")
        .and_then(|stream| stream["duration_ms"].as_i64());
    let audio_duration_ms = streams
        .iter()
        .find(|stream| stream["type"] == "audio")
        .and_then(|stream| stream["duration_ms"].as_i64());
    if let (Some(video_duration_ms), Some(audio_duration_ms)) =
        (video_duration_ms, audio_duration_ms)
    {
        assert!(
            (video_duration_ms - audio_duration_ms).abs() <= 500,
            "transcoded A/V stream durations should remain close enough for sync smoke coverage: {output_probe}"
        );
    }
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
#[tokio::test]
async fn real_demo_mov_files_transcode_and_extract_configurable_covers_to_demos_dir() {
    let _h264_guard = H264_MEDIA_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let demo_dir = std::path::Path::new("/Volumes/KIOXIA/Mp/demos");
    let samples = [
        ("IMG_0797.MOV", 0_i64),
        ("IMG_0798.MOV", 270_i64),
        ("IMG_0799.MOV", 90_i64),
    ];
    for (sample, _) in samples {
        assert!(
            demo_dir.join(sample).is_file(),
            "real MOV sample must exist: {}",
            demo_dir.join(sample).display()
        );
    }

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let manager = FileManager::new_with_storage_options_and_app_id(
        test_file_client(49).await,
        Some(
            temp_dir
                .path()
                .join("sdk-data")
                .to_string_lossy()
                .to_string(),
        ),
        Some(StorageBackend::Memory),
        49,
    )
    .await
    .expect("file manager");
    let probe: Value =
        serde_json::from_str(&manager.ffmpeg_probe_json()).expect("probe should be valid json");
    if !probe["has_h264_encoder"].as_bool().unwrap_or(false) {
        eprintln!("skip real MOV transcode test: linked FFmpeg has no H.264 encoder");
        return;
    }

    for (sample, expected_rotation_degrees) in samples {
        let input_path = demo_dir.join(sample);
        let stem = sample.trim_end_matches(".MOV");
        let compressed_path = demo_dir.join(format!("{stem}.sdk-compressed.mp4"));
        let cover_jpg_path = demo_dir.join(format!("{stem}.sdk-cover-q72.jpg"));
        let cover_png_path = demo_dir.join(format!("{stem}.sdk-cover.png"));
        let _ = std::fs::remove_file(&compressed_path);
        let _ = std::fs::remove_file(&cover_jpg_path);
        let _ = std::fs::remove_file(&cover_png_path);

        let probe_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "probe",
                    "input": {"kind": "local_file", "local_path": input_path},
                })
                .to_string(),
            )
            .await
            .expect("probe real MOV");
        assert_eq!(
            probe_task.status.as_str(),
            "completed",
            "real MOV probe should complete for {sample}: {:?}",
            probe_task.error
        );
        let input_probe: Value =
            serde_json::from_str(&probe_task.result_json.expect("input probe json"))
                .expect("input probe parses");
        assert!(
            input_probe["streams"]
                .as_array()
                .expect("input streams array")
                .iter()
                .any(|stream| stream["type"] == "video"),
            "real MOV should contain a video stream: {input_probe}"
        );
        let input_video = input_probe["streams"]
            .as_array()
            .expect("input streams array")
            .iter()
            .find(|stream| stream["type"] == "video")
            .expect("input video stream");
        assert_eq!(
            input_video["rotation_degrees"].as_i64().unwrap_or_default(),
            expected_rotation_degrees,
            "SDK probe should normalize MP4 display matrix using message_media.rs get_rotation semantics for {sample}: {input_probe}"
        );

        let transcode_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "transcode",
                    "input": {"kind": "local_file", "local_path": input_path},
                    "options": {
                        "container": "mp4",
                        "video_codec": "h264",
                        "audio_codec": "copy",
                        "max_width": 720,
                        "max_height": 720,
                        "video_bitrate": 450000,
                        "keep_original_when_smaller": false,
                        "output_local_path": compressed_path
                    },
                })
                .to_string(),
            )
            .await
            .expect("transcode real MOV");
        assert_eq!(
            transcode_task.status.as_str(),
            "completed",
            "real MOV transcode should complete for {sample}: {:?}",
            transcode_task.error
        );
        assert_eq!(
            transcode_task.output_local_path.as_deref(),
            Some(compressed_path.to_string_lossy().as_ref())
        );
        let transcode_result: Value =
            serde_json::from_str(&transcode_task.result_json.expect("transcode result json"))
                .expect("transcode result parses");
        assert_eq!(transcode_result["engine"], "ffmpeg-linked");
        assert_eq!(
            transcode_result["input_rotation_degrees"]
                .as_i64()
                .unwrap_or_default(),
            expected_rotation_degrees,
            "transcode should use the same normalized rotation as probe for {sample}: {transcode_result}"
        );
        assert_eq!(
            transcode_result["output"]["local_path"].as_str(),
            Some(compressed_path.to_string_lossy().as_ref())
        );
        assert_eq!(transcode_result["output"]["container"], "mp4");
        assert!(
            compressed_path.is_file(),
            "compressed MP4 should be written"
        );
        let original_size = std::fs::metadata(&input_path)
            .expect("input metadata")
            .len();
        let compressed_size = std::fs::metadata(&compressed_path)
            .expect("compressed metadata")
            .len();
        assert!(compressed_size > 0, "compressed MP4 must not be empty");
        assert!(
            compressed_size < original_size,
            "compressed MP4 should be smaller than source for {sample}: original={original_size}, compressed={compressed_size}"
        );

        let output_probe_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "probe",
                    "input": {"kind": "local_file", "local_path": compressed_path},
                })
                .to_string(),
            )
            .await
            .expect("probe compressed MOV output");
        assert_eq!(
            output_probe_task.status.as_str(),
            "completed",
            "compressed output should be probeable for {sample}: {:?}",
            output_probe_task.error
        );
        let output_probe: Value =
            serde_json::from_str(&output_probe_task.result_json.expect("output probe json"))
                .expect("output probe parses");
        let output_video = output_probe["streams"]
            .as_array()
            .expect("output streams array")
            .iter()
            .find(|stream| stream["type"] == "video")
            .expect("compressed output video stream");
        assert_eq!(output_video["rotation_degrees"], 0);

        let jpg_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "extract_thumbnail",
                    "input": {"kind": "local_file", "local_path": input_path},
                    "options": {
                        "format": "jpg",
                        "quality": 72,
                        "output_local_path": cover_jpg_path
                    },
                })
                .to_string(),
            )
            .await
            .expect("extract JPG cover");
        assert_eq!(
            jpg_task.status.as_str(),
            "completed",
            "JPG cover extraction should complete for {sample}: {:?}",
            jpg_task.error
        );
        assert_eq!(
            jpg_task.output_local_path.as_deref(),
            Some(cover_jpg_path.to_string_lossy().as_ref())
        );
        let jpg_bytes = std::fs::read(&cover_jpg_path).expect("read JPG cover");
        assert!(jpg_bytes.starts_with(&[0xff, 0xd8, 0xff]));
        let jpg_result: Value = serde_json::from_str(
            &jpg_task
                .result_json
                .as_deref()
                .expect("JPG thumbnail result json"),
        )
        .expect("JPG thumbnail result parses");
        assert_eq!(jpg_result["format"], "jpg");
        assert_eq!(jpg_result["mime_type"], "image/jpeg");
        assert_eq!(jpg_result["quality"], 72);
        if expected_rotation_degrees == 90 || expected_rotation_degrees == 270 {
            assert_eq!(
                jpg_result["output"]["width"].as_u64().unwrap_or_default(),
                1080,
                "JPG cover should bake phone video orientation into pixels for {sample}: {jpg_result}"
            );
            assert_eq!(
                jpg_result["output"]["height"].as_u64().unwrap_or_default(),
                1920,
                "JPG cover should bake phone video orientation into pixels for {sample}: {jpg_result}"
            );
        }

        let png_task = manager
            .enqueue_media_task_json(
                &serde_json::json!({
                    "op": "extract_thumbnail",
                    "input": {"kind": "local_file", "local_path": input_path},
                    "options": {
                        "format": "png",
                        "output_local_path": cover_png_path
                    },
                })
                .to_string(),
            )
            .await
            .expect("extract PNG cover");
        assert_eq!(
            png_task.status.as_str(),
            "completed",
            "PNG cover extraction should complete for {sample}: {:?}",
            png_task.error
        );
        let png_bytes = std::fs::read(&cover_png_path).expect("read PNG cover");
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let png_result: Value =
            serde_json::from_str(&png_task.result_json.expect("PNG thumbnail result json"))
                .expect("PNG thumbnail result parses");
        assert_eq!(png_result["format"], "png");
        assert_eq!(png_result["mime_type"], "image/png");
        if expected_rotation_degrees == 90 || expected_rotation_degrees == 270 {
            assert_eq!(
                png_result["output"]["width"].as_u64().unwrap_or_default(),
                1080,
                "PNG cover should bake phone video orientation into pixels for {sample}: {png_result}"
            );
            assert_eq!(
                png_result["output"]["height"].as_u64().unwrap_or_default(),
                1920,
                "PNG cover should bake phone video orientation into pixels for {sample}: {png_result}"
            );
        }
        assert!(
            jpg_bytes.len() < png_bytes.len(),
            "JPG cover should demonstrate compression is available for {sample}: jpg={}, png={}",
            jpg_bytes.len(),
            png_bytes.len()
        );
    }
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
fn find_ffmpeg_bin() -> Option<std::path::PathBuf> {
    std::env::var_os("MP_TEST_FFMPEG_BIN")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::process::Command::new("which")
                .arg("ffmpeg")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    (!path.is_empty()).then(|| std::path::PathBuf::from(path))
                })
        })
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
