use crate::{SdkError, SdkResult};

use super::MediaTaskRequest;

pub const COMPOSITION_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositionEnginePolicy {
    PreferSdkFfmpeg,
    ForceSdkFfmpeg,
    PreferPlatformNative,
    ForcePlatformNative,
    Auto,
}

impl CompositionEnginePolicy {
    pub fn parse(value: Option<&str>) -> SdkResult<Self> {
        match value.unwrap_or("PreferSdkFfmpeg").trim() {
            "" | "PreferSdkFfmpeg" => Ok(Self::PreferSdkFfmpeg),
            "ForceSdkFfmpeg" => Ok(Self::ForceSdkFfmpeg),
            "PreferPlatformNative" => Ok(Self::PreferPlatformNative),
            "ForcePlatformNative" => Ok(Self::ForcePlatformNative),
            "Auto" => Ok(Self::Auto),
            other => Err(SdkError::invalid_input(format!(
                "UnsupportedMediaCompositionEngine: unsupported engine_policy={other}"
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PreferSdkFfmpeg => "PreferSdkFfmpeg",
            Self::ForceSdkFfmpeg => "ForceSdkFfmpeg",
            Self::PreferPlatformNative => "PreferPlatformNative",
            Self::ForcePlatformNative => "ForcePlatformNative",
            Self::Auto => "Auto",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompositionRequestSummary {
    pub engine_policy: CompositionEnginePolicy,
    pub output_container: String,
    pub output_extension: String,
    pub output_local_path: Option<String>,
    pub source_file_ids: Vec<String>,
    pub audio_mix_policy: CompositionAudioMixPolicy,
    pub single_video: Option<CompositionSingleVideo>,
    pub video_with_audio: Option<CompositionVideoWithAudio>,
    pub video_with_audio_mix: Option<CompositionVideoWithAudioMix>,
    pub video_with_image_overlay: Option<CompositionVideoWithImageOverlay>,
    pub video_with_webm_overlay: Option<CompositionVideoWithWebmOverlay>,
    pub video_with_tgs_overlay: Option<CompositionVideoWithTgsOverlay>,
    pub video_with_overlays: Option<CompositionVideoWithOverlays>,
    pub duration_ms: i64,
    pub resolution_preset: Option<String>,
    pub fps: Option<i64>,
    pub quality: Option<String>,
    pub audio_codec: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositionAudioMixPolicy {
    None,
    Replace,
    Mix,
    KeepOriginal,
}

impl CompositionAudioMixPolicy {
    fn parse(value: Option<&str>, audio_codec: &str) -> SdkResult<Self> {
        let default_policy = if audio_codec == "none" {
            "none"
        } else {
            "replace"
        };
        match value.unwrap_or(default_policy).trim() {
            "" => Self::parse(Some(default_policy), audio_codec),
            "none" => Ok(Self::None),
            "replace" => Ok(Self::Replace),
            "mix" => Ok(Self::Mix),
            "keep_original" => Ok(Self::KeepOriginal),
            other => Err(SdkError::invalid_input(format!(
                "InvalidTimeline: output.audio_mix_policy must be one of none|replace|mix|keep_original, got {other}"
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Replace => "replace",
            Self::Mix => "mix",
            Self::KeepOriginal => "keep_original",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompositionSingleVideo {
    pub file_id: String,
    pub start_ms: i64,
    pub duration_ms: Option<i64>,
    pub source_start_ms: i64,
    pub orientation: CompositionTrackOrientation,
}

#[derive(Debug, Clone)]
pub struct CompositionAudioTrack {
    pub file_id: String,
    pub start_ms: i64,
    pub duration_ms: Option<i64>,
    pub source_start_ms: i64,
    pub volume: f64,
    pub fade_in_ms: i64,
    pub fade_out_ms: i64,
}

#[derive(Debug, Clone)]
pub struct CompositionVisualOverlayTrack {
    pub id: String,
    pub kind: String,
    pub file_id: String,
    pub start_ms: i64,
    pub duration_ms: Option<i64>,
    pub source_start_ms: i64,
    pub transform: CompositionOverlayTransform,
    pub keyframes: Vec<CompositionOverlayKeyframe>,
    pub render_loop: bool,
    pub render_background: String,
}

#[derive(Debug, Clone)]
pub struct CompositionOverlayTransform {
    pub center_x: f64,
    pub center_y: f64,
    pub width: f64,
    pub height: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
    pub rotation_deg: f64,
    pub scale: f64,
    pub opacity: f64,
    pub z_index: i64,
}

#[derive(Debug, Clone)]
pub struct CompositionTrackOrientation {
    pub mode: String,
    pub apply_display_matrix: bool,
}

#[derive(Debug, Clone)]
pub struct CompositionOverlayKeyframe {
    pub at_ms: i64,
    pub center_x: Option<f64>,
    pub center_y: Option<f64>,
    pub scale: Option<f64>,
    pub rotation_deg: Option<f64>,
    pub opacity: Option<f64>,
    pub interpolation: String,
}

#[derive(Debug, Clone)]
pub struct CompositionVideoWithAudio {
    pub video: CompositionSingleVideo,
    pub audio: CompositionAudioTrack,
}

#[derive(Debug, Clone)]
pub struct CompositionVideoWithAudioMix {
    pub video: CompositionSingleVideo,
    pub audio_tracks: Vec<CompositionAudioTrack>,
    pub policy: CompositionAudioMixPolicy,
}

#[derive(Debug, Clone)]
pub struct CompositionVideoWithImageOverlay {
    pub video: CompositionSingleVideo,
    pub overlay: CompositionVisualOverlayTrack,
}

#[derive(Debug, Clone)]
pub struct CompositionVideoWithWebmOverlay {
    pub video: CompositionSingleVideo,
    pub overlay: CompositionVisualOverlayTrack,
}

#[derive(Debug, Clone)]
pub struct CompositionVideoWithTgsOverlay {
    pub video: CompositionSingleVideo,
    pub overlay: CompositionVisualOverlayTrack,
}

#[derive(Debug, Clone)]
pub struct CompositionVideoWithOverlays {
    pub video: CompositionSingleVideo,
    pub overlays: Vec<CompositionVisualOverlayTrack>,
}

pub fn validate_request(request: &MediaTaskRequest) -> SdkResult<CompositionRequestSummary> {
    let engine_policy = CompositionEnginePolicy::parse(request.engine_policy.as_deref())?;
    let output = required_object(&request.output, "output")?;
    let timeline = required_object(&request.timeline, "timeline")?;

    let container = string_field(output, "container", "mp4")?.to_ascii_lowercase();
    if container != "mp4" {
        return Err(SdkError::invalid_input(format!(
            "UnsupportedCodec: media composition first stage supports output.container=mp4, got {container}"
        )));
    }
    let video_codec = string_field(output, "video_codec", "h264")?.to_ascii_lowercase();
    if video_codec != "h264" {
        return Err(SdkError::invalid_input(format!(
            "UnsupportedCodec: media composition first stage supports output.video_codec=h264, got {video_codec}"
        )));
    }
    let audio_codec = string_field(output, "audio_codec", "aac")?.to_ascii_lowercase();
    if !matches!(audio_codec.as_str(), "aac" | "copy" | "none") {
        return Err(SdkError::invalid_input(format!(
            "UnsupportedCodec: media composition first stage supports output.audio_codec=aac|copy|none, got {audio_codec}"
        )));
    }
    let audio_mix_policy = CompositionAudioMixPolicy::parse(
        output
            .get("audio_mix_policy")
            .and_then(|value| value.as_str()),
        &audio_codec,
    )?;
    let orientation_policy = string_field(output, "orientation_policy", "bake")?;
    if orientation_policy != "bake" {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: media composition requires output.orientation_policy=bake, got {orientation_policy}"
        )));
    }
    let fps = output.get("fps").and_then(|value| value.as_i64());
    if let Some(fps) = fps {
        if fps <= 0 || fps > 240 {
            return Err(SdkError::invalid_input(format!(
                "InvalidTimeline: output.fps must be 1..240, got {fps}"
            )));
        }
    }
    let resolution_preset = output
        .get("resolution_preset")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(validate_resolution_preset)
        .transpose()?;
    let quality = output
        .get("quality")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(validate_quality)
        .transpose()?;
    let output_local_path = output
        .get("output_local_path")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);

    let duration_ms = timeline
        .get("duration_ms")
        .and_then(|value| value.as_i64())
        .ok_or_else(|| {
            SdkError::invalid_input("InvalidTimeline: timeline.duration_ms is required")
        })?;
    if duration_ms <= 0 {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.duration_ms must be > 0, got {duration_ms}"
        )));
    }

    let canvas = required_object(
        timeline.get("canvas").ok_or_else(|| {
            SdkError::invalid_input("InvalidTimeline: timeline.canvas is required")
        })?,
        "timeline.canvas",
    )?;
    let canvas_width = canvas
        .get("width")
        .and_then(|value| value.as_i64())
        .unwrap_or_default();
    let canvas_height = canvas
        .get("height")
        .and_then(|value| value.as_i64())
        .unwrap_or_default();
    if canvas_width <= 0 || canvas_height <= 0 {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.canvas width/height must be > 0, got {canvas_width}x{canvas_height}"
        )));
    }

    let tracks = timeline
        .get("tracks")
        .and_then(|value| value.as_array())
        .ok_or_else(|| {
            SdkError::invalid_input("InvalidTimeline: timeline.tracks must be an array")
        })?;
    if tracks.is_empty() {
        return Err(SdkError::invalid_input(
            "InvalidTimeline: timeline.tracks cannot be empty",
        ));
    }

    let mut seen_ids = std::collections::HashSet::new();
    let mut source_file_ids = Vec::new();
    let mut video_tracks = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut image_tracks = Vec::new();
    let mut webm_tracks = Vec::new();
    let mut tgs_tracks = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        let track_object = track.as_object().ok_or_else(|| {
            SdkError::invalid_input(format!(
                "InvalidTimeline: timeline.tracks[{index}] must be an object"
            ))
        })?;
        let track_id = track_object
            .get("id")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].id is required"
                ))
            })?;
        if !seen_ids.insert(track_id.to_string()) {
            return Err(SdkError::invalid_input(format!(
                "InvalidTimeline: duplicate track id '{track_id}'"
            )));
        }
        let kind = track_object
            .get("kind")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].kind is required"
                ))
            })?;
        if !matches!(kind, "video" | "image" | "tgs" | "webm" | "audio") {
            return Err(SdkError::invalid_input(format!(
                "InvalidTimeline: unsupported track kind '{kind}'"
            )));
        }
        let source_file_id = validate_track_source(track_object, index, &mut source_file_ids)?;
        let track_time = validate_track_time(track_object, index)?;
        let orientation = if kind == "video" {
            Some(validate_track_orientation(track_object, index)?)
        } else {
            None
        };
        let transform = if kind != "audio" {
            Some(validate_track_transform(
                track_object,
                index,
                matches!(kind, "image" | "tgs" | "webm"),
            )?)
        } else {
            None
        };
        let keyframes = if matches!(kind, "image" | "tgs" | "webm") {
            validate_overlay_keyframes(track_object, index)?
        } else {
            Vec::new()
        };
        let render = if matches!(kind, "tgs" | "webm") {
            Some(validate_track_render(track_object, index)?)
        } else {
            None
        };
        if kind == "video" {
            video_tracks.push(CompositionSingleVideo {
                file_id: source_file_id,
                start_ms: track_time.start_ms,
                duration_ms: track_time.duration_ms,
                source_start_ms: track_time.source_start_ms,
                orientation: orientation.expect("video orientation validated above"),
            });
        } else if kind == "audio" {
            let audio_mix = validate_audio_mix(track_object, index)?;
            audio_tracks.push(CompositionAudioTrack {
                file_id: source_file_id,
                start_ms: track_time.start_ms,
                duration_ms: track_time.duration_ms,
                source_start_ms: track_time.source_start_ms,
                volume: audio_mix.volume,
                fade_in_ms: audio_mix.fade_in_ms,
                fade_out_ms: audio_mix.fade_out_ms,
            });
        } else if kind == "image" {
            image_tracks.push(CompositionVisualOverlayTrack {
                id: track_id.to_string(),
                kind: kind.to_string(),
                file_id: source_file_id,
                start_ms: track_time.start_ms,
                duration_ms: track_time.duration_ms,
                source_start_ms: track_time.source_start_ms,
                transform: transform.expect("visual transform validated above"),
                keyframes,
                render_loop: true,
                render_background: "transparent".to_string(),
            });
        } else if kind == "webm" {
            let render = render.expect("animated render validated above");
            webm_tracks.push(CompositionVisualOverlayTrack {
                id: track_id.to_string(),
                kind: kind.to_string(),
                file_id: source_file_id,
                start_ms: track_time.start_ms,
                duration_ms: track_time.duration_ms,
                source_start_ms: track_time.source_start_ms,
                transform: transform.expect("visual transform validated above"),
                keyframes,
                render_loop: render.loop_enabled,
                render_background: render.background,
            });
        } else if kind == "tgs" {
            let render = render.expect("animated render validated above");
            tgs_tracks.push(CompositionVisualOverlayTrack {
                id: track_id.to_string(),
                kind: kind.to_string(),
                file_id: source_file_id,
                start_ms: track_time.start_ms,
                duration_ms: track_time.duration_ms,
                source_start_ms: track_time.source_start_ms,
                transform: transform.expect("visual transform validated above"),
                keyframes,
                render_loop: render.loop_enabled,
                render_background: render.background,
            });
        }
    }
    let single_video = if tracks.len() == 1 && video_tracks.len() == 1 {
        video_tracks.first().cloned()
    } else {
        None
    };
    let video_with_audio =
        if tracks.len() == 2 && video_tracks.len() == 1 && audio_tracks.len() == 1 {
            Some(CompositionVideoWithAudio {
                video: video_tracks[0].clone(),
                audio: audio_tracks[0].clone(),
            })
        } else {
            None
        };
    let video_with_audio_mix = if video_tracks.len() == 1
        && !audio_tracks.is_empty()
        && image_tracks.is_empty()
        && webm_tracks.is_empty()
        && tgs_tracks.is_empty()
    {
        Some(CompositionVideoWithAudioMix {
            video: video_tracks[0].clone(),
            audio_tracks: audio_tracks.clone(),
            policy: audio_mix_policy,
        })
    } else {
        None
    };
    let video_with_image_overlay =
        if tracks.len() == 2 && video_tracks.len() == 1 && image_tracks.len() == 1 {
            Some(CompositionVideoWithImageOverlay {
                video: video_tracks[0].clone(),
                overlay: image_tracks[0].clone(),
            })
        } else {
            None
        };
    let video_with_webm_overlay =
        if tracks.len() == 2 && video_tracks.len() == 1 && webm_tracks.len() == 1 {
            Some(CompositionVideoWithWebmOverlay {
                video: video_tracks[0].clone(),
                overlay: webm_tracks[0].clone(),
            })
        } else {
            None
        };
    let video_with_tgs_overlay =
        if tracks.len() == 2 && video_tracks.len() == 1 && tgs_tracks.len() == 1 {
            Some(CompositionVideoWithTgsOverlay {
                video: video_tracks[0].clone(),
                overlay: tgs_tracks[0].clone(),
            })
        } else {
            None
        };
    let mut overlays = Vec::new();
    overlays.extend(image_tracks.iter().cloned());
    overlays.extend(webm_tracks.iter().cloned());
    overlays.extend(tgs_tracks.iter().cloned());
    overlays.sort_by_key(|overlay| overlay.transform.z_index);
    let video_with_overlays =
        if video_tracks.len() == 1 && overlays.len() > 1 && audio_tracks.is_empty() {
            Some(CompositionVideoWithOverlays {
                video: video_tracks[0].clone(),
                overlays,
            })
        } else {
            None
        };

    Ok(CompositionRequestSummary {
        engine_policy,
        output_container: container,
        output_extension: "mp4".to_string(),
        output_local_path,
        source_file_ids,
        audio_mix_policy,
        single_video,
        video_with_audio,
        video_with_audio_mix,
        video_with_image_overlay,
        video_with_webm_overlay,
        video_with_tgs_overlay,
        video_with_overlays,
        duration_ms,
        resolution_preset,
        fps,
        quality,
        audio_codec,
    })
}

pub fn capabilities_json() -> String {
    serde_json::json!({
        "schema_version": COMPOSITION_SCHEMA_VERSION,
        "status": "planned",
        "engines": {
            "sdk_ffmpeg": {
                "available": cfg!(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))),
                "name": if cfg!(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))) {
                    "ffmpeg-linked"
                } else {
                    "none"
                }
            },
            "platform_native": {
                "available": false,
                "name": "PlatformMediaCompositionProcessor",
                "registration_required": true
            },
            "wasm": {
                "available": cfg!(target_arch = "wasm32"),
                "registration_required": true
            }
        },
        "engine_policies": [
            "PreferSdkFfmpeg",
            "ForceSdkFfmpeg",
            "PreferPlatformNative",
            "ForcePlatformNative",
            "Auto"
        ],
        "output": {
            "default_container": "mp4",
            "containers": ["mp4"],
            "video_codecs": ["h264"],
            "audio_codecs": ["aac", "copy", "none"],
            "resolution_presets": ["240p", "360p", "480p", "720p", "1080p"],
            "orientation_policy": "bake"
        },
        "tracks": ["video", "image", "tgs", "webm", "audio"],
        "orientation": {
            "default_mode": "auto",
            "modes": ["auto"],
            "apply_display_matrix": true
        },
        "transform": {
            "coordinate_space": "normalized",
            "keyframe_interpolation": ["linear", "hold"]
        },
        "render": {
            "loop": true,
            "background": "transparent"
        }
    })
    .to_string()
}

fn validate_resolution_preset(value: &str) -> SdkResult<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "240p" | "360p" | "480p" | "720p" | "1080p"
    ) {
        Ok(normalized)
    } else {
        Err(SdkError::invalid_input(format!(
            "InvalidTimeline: output.resolution_preset must be one of 240p|360p|480p|720p|1080p, got {value}"
        )))
    }
}

fn validate_quality(value: &str) -> SdkResult<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "very_low" | "low" | "medium" | "high" | "very_high"
    ) {
        Ok(normalized)
    } else {
        Err(SdkError::invalid_input(format!(
            "InvalidTimeline: output.quality must be one of very_low|low|medium|high|very_high, got {value}"
        )))
    }
}

fn required_object<'a>(
    value: &'a serde_json::Value,
    field: &str,
) -> SdkResult<&'a serde_json::Map<String, serde_json::Value>> {
    value
        .as_object()
        .ok_or_else(|| SdkError::invalid_input(format!("InvalidTimeline: {field} is required")))
}

fn string_field(
    object: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    default_value: &str,
) -> SdkResult<String> {
    match object.get(field) {
        Some(value) => value
            .as_str()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                SdkError::invalid_input(format!("InvalidTimeline: output.{field} must be a string"))
            }),
        None => Ok(default_value.to_string()),
    }
}

fn validate_track_source(
    track_object: &serde_json::Map<String, serde_json::Value>,
    index: usize,
    source_file_ids: &mut Vec<String>,
) -> SdkResult<String> {
    let source = track_object
        .get("source")
        .and_then(|value| value.as_object())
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
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].source.kind must be cached_file"
        )));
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
    let file_id = file_id.to_string();
    source_file_ids.push(file_id.clone());
    Ok(file_id)
}

#[derive(Debug, Clone, Copy)]
struct CompositionTrackTime {
    start_ms: i64,
    duration_ms: Option<i64>,
    source_start_ms: i64,
}

#[derive(Debug, Clone)]
struct CompositionTrackRender {
    loop_enabled: bool,
    background: String,
}

#[derive(Debug, Clone, Copy)]
struct CompositionAudioMix {
    volume: f64,
    fade_in_ms: i64,
    fade_out_ms: i64,
}

fn validate_audio_mix(
    track_object: &serde_json::Map<String, serde_json::Value>,
    index: usize,
) -> SdkResult<CompositionAudioMix> {
    let mix = track_object.get("mix").and_then(|value| value.as_object());
    let volume = mix
        .and_then(|value| value.get("volume"))
        .or_else(|| track_object.get("volume"))
        .and_then(|value| value.as_f64())
        .unwrap_or(1.0);
    if !(0.0..=4.0).contains(&volume) {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].mix.volume must be 0.0..4.0"
        )));
    }
    let fade_in_ms = mix
        .and_then(|value| value.get("fade_in_ms"))
        .or_else(|| track_object.get("fade_in_ms"))
        .and_then(|value| value.as_i64())
        .unwrap_or(0);
    let fade_out_ms = mix
        .and_then(|value| value.get("fade_out_ms"))
        .or_else(|| track_object.get("fade_out_ms"))
        .and_then(|value| value.as_i64())
        .unwrap_or(0);
    if fade_in_ms < 0 {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].mix.fade_in_ms must be >= 0"
        )));
    }
    if fade_out_ms < 0 {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].mix.fade_out_ms must be >= 0"
        )));
    }
    Ok(CompositionAudioMix {
        volume,
        fade_in_ms,
        fade_out_ms,
    })
}

fn validate_track_render(
    track_object: &serde_json::Map<String, serde_json::Value>,
    index: usize,
) -> SdkResult<CompositionTrackRender> {
    let Some(render) = track_object.get("render") else {
        return Ok(CompositionTrackRender {
            loop_enabled: true,
            background: "transparent".to_string(),
        });
    };
    let render = render.as_object().ok_or_else(|| {
        SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].render must be an object"
        ))
    })?;
    let loop_enabled = render
        .get("loop")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let background = render
        .get("background")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("transparent")
        .to_ascii_lowercase();
    if background != "transparent" {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].render.background must be transparent"
        )));
    }
    Ok(CompositionTrackRender {
        loop_enabled,
        background,
    })
}

fn validate_track_time(
    track_object: &serde_json::Map<String, serde_json::Value>,
    index: usize,
) -> SdkResult<CompositionTrackTime> {
    let Some(time) = track_object.get("time") else {
        return Ok(CompositionTrackTime {
            start_ms: 0,
            duration_ms: None,
            source_start_ms: 0,
        });
    };
    let time = time.as_object().ok_or_else(|| {
        SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].time must be an object"
        ))
    })?;
    for field in ["start_ms", "duration_ms", "source_start_ms"] {
        if let Some(value) = time.get(field) {
            let number = value.as_i64().ok_or_else(|| {
                SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].time.{field} must be an integer"
                ))
            })?;
            if number < 0 {
                return Err(SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].time.{field} must be >= 0"
                )));
            }
            if field == "duration_ms" && number == 0 {
                return Err(SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].time.duration_ms must be > 0"
                )));
            }
        }
    }
    Ok(CompositionTrackTime {
        start_ms: time
            .get("start_ms")
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
        duration_ms: time.get("duration_ms").and_then(|value| value.as_i64()),
        source_start_ms: time
            .get("source_start_ms")
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
    })
}

fn validate_track_orientation(
    track_object: &serde_json::Map<String, serde_json::Value>,
    index: usize,
) -> SdkResult<CompositionTrackOrientation> {
    let Some(orientation) = track_object.get("orientation") else {
        return Ok(CompositionTrackOrientation {
            mode: "auto".to_string(),
            apply_display_matrix: true,
        });
    };
    let orientation = orientation.as_object().ok_or_else(|| {
        SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].orientation must be an object"
        ))
    })?;
    let mode = orientation
        .get("mode")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("auto")
        .to_ascii_lowercase();
    if mode != "auto" {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].orientation.mode must be auto"
        )));
    }
    let apply_display_matrix = orientation
        .get("apply_display_matrix")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    if !apply_display_matrix {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].orientation.apply_display_matrix must be true"
        )));
    }
    Ok(CompositionTrackOrientation {
        mode,
        apply_display_matrix,
    })
}

fn validate_overlay_keyframes(
    track_object: &serde_json::Map<String, serde_json::Value>,
    index: usize,
) -> SdkResult<Vec<CompositionOverlayKeyframe>> {
    let Some(value) = track_object.get("keyframes") else {
        return Ok(Vec::new());
    };
    let keyframes = value.as_array().ok_or_else(|| {
        SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].keyframes must be an array"
        ))
    })?;
    let mut parsed = Vec::with_capacity(keyframes.len());
    let mut last_at_ms = None;
    for (keyframe_index, keyframe) in keyframes.iter().enumerate() {
        let keyframe = keyframe.as_object().ok_or_else(|| {
            SdkError::invalid_input(format!(
                "InvalidTimeline: timeline.tracks[{index}].keyframes[{keyframe_index}] must be an object"
            ))
        })?;
        let at_ms = keyframe
            .get("at_ms")
            .or_else(|| keyframe.get("time_ms"))
            .and_then(|value| value.as_i64())
            .ok_or_else(|| {
                SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].keyframes[{keyframe_index}].at_ms is required"
                ))
            })?;
        if at_ms < 0 {
            return Err(SdkError::invalid_input(format!(
                "InvalidTimeline: timeline.tracks[{index}].keyframes[{keyframe_index}].at_ms must be >= 0"
            )));
        }
        if last_at_ms.is_some_and(|last| at_ms <= last) {
            return Err(SdkError::invalid_input(format!(
                "InvalidTimeline: timeline.tracks[{index}].keyframes must be sorted by increasing at_ms"
            )));
        }
        last_at_ms = Some(at_ms);
        let center = keyframe.get("center").and_then(|value| value.as_object());
        let center_x = center
            .map(|value| normalized_number(value, "keyframes.center.x", index))
            .transpose()?;
        let center_y = center
            .map(|value| normalized_number(value, "keyframes.center.y", index))
            .transpose()?;
        let scale = optional_f64(keyframe, "scale").transpose()?;
        if let Some(scale) = scale {
            if !(0.0..=16.0).contains(&scale) || scale == 0.0 {
                return Err(SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].keyframes[{keyframe_index}].scale must be > 0.0 and <= 16.0"
                )));
            }
        }
        let opacity = optional_f64(keyframe, "opacity").transpose()?;
        if let Some(opacity) = opacity {
            if !(0.0..=1.0).contains(&opacity) {
                return Err(SdkError::invalid_input(format!(
                    "InvalidTimeline: timeline.tracks[{index}].keyframes[{keyframe_index}].opacity must be 0.0..1.0"
                )));
            }
        }
        let interpolation = keyframe
            .get("interpolation")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("linear")
            .to_ascii_lowercase();
        if !matches!(interpolation.as_str(), "linear" | "hold") {
            return Err(SdkError::invalid_input(format!(
                "InvalidTimeline: timeline.tracks[{index}].keyframes[{keyframe_index}].interpolation must be linear|hold"
            )));
        }
        parsed.push(CompositionOverlayKeyframe {
            at_ms,
            center_x,
            center_y,
            scale,
            rotation_deg: optional_f64(keyframe, "rotation_deg").transpose()?,
            opacity,
            interpolation,
        });
    }
    Ok(parsed)
}

fn validate_track_transform(
    track_object: &serde_json::Map<String, serde_json::Value>,
    index: usize,
    require_geometry: bool,
) -> SdkResult<CompositionOverlayTransform> {
    let transform = track_object
        .get("transform")
        .and_then(|value| value.as_object())
        .ok_or_else(|| {
            SdkError::invalid_input(format!(
                "InvalidTimeline: timeline.tracks[{index}].transform is required"
            ))
        })?;
    let coordinate_space = transform
        .get("coordinate_space")
        .and_then(|value| value.as_str())
        .unwrap_or("normalized");
    if coordinate_space != "normalized" {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].transform.coordinate_space=normalized is required"
        )));
    }
    let center = transform.get("center").and_then(|value| value.as_object());
    let size = transform.get("size").and_then(|value| value.as_object());
    if require_geometry && center.is_none() {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].transform.center is required"
        )));
    }
    if require_geometry && size.is_none() {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].transform.size is required"
        )));
    }
    let anchor = transform.get("anchor").and_then(|value| value.as_object());
    let center_x = center
        .map(|value| normalized_number(value, "center.x", index))
        .transpose()?
        .unwrap_or(0.5);
    let center_y = center
        .map(|value| normalized_number(value, "center.y", index))
        .transpose()?
        .unwrap_or(0.5);
    let width = size
        .map(|value| positive_normalized_number(value, "size.width", index))
        .transpose()?
        .unwrap_or(1.0);
    let height = size
        .map(|value| positive_normalized_number(value, "size.height", index))
        .transpose()?
        .unwrap_or(1.0);
    let anchor_x = anchor
        .map(|value| normalized_number(value, "anchor.x", index))
        .transpose()?
        .unwrap_or(0.5);
    let anchor_y = anchor
        .map(|value| normalized_number(value, "anchor.y", index))
        .transpose()?
        .unwrap_or(0.5);
    let opacity = transform
        .get("opacity")
        .and_then(|value| value.as_f64())
        .unwrap_or(1.0);
    if !(0.0..=1.0).contains(&opacity) {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].transform.opacity must be 0.0..1.0"
        )));
    }
    let scale = transform
        .get("scale")
        .and_then(|value| value.as_f64())
        .unwrap_or(1.0);
    if !(0.0..=16.0).contains(&scale) || scale == 0.0 {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{index}].transform.scale must be > 0.0 and <= 16.0"
        )));
    }
    Ok(CompositionOverlayTransform {
        center_x,
        center_y,
        width,
        height,
        anchor_x,
        anchor_y,
        rotation_deg: transform
            .get("rotation_deg")
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        scale,
        opacity,
        z_index: transform
            .get("z_index")
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
    })
}

fn optional_f64<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> Option<SdkResult<f64>> {
    object.get(field).map(|value| {
        value.as_f64().ok_or_else(|| {
            SdkError::invalid_input(format!(
                "InvalidTimeline: keyframe.{field} must be a number"
            ))
        })
    })
}

fn normalized_number(
    object: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    track_index: usize,
) -> SdkResult<f64> {
    let key = field.rsplit('.').next().unwrap_or(field);
    let value = object
        .get(key)
        .and_then(|value| value.as_f64())
        .ok_or_else(|| {
            SdkError::invalid_input(format!(
                "InvalidTimeline: timeline.tracks[{track_index}].transform.{field} must be a number"
            ))
        })?;
    if !(0.0..=1.0).contains(&value) {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{track_index}].transform.{field} must be 0.0..1.0"
        )));
    }
    Ok(value)
}

fn positive_normalized_number(
    object: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    track_index: usize,
) -> SdkResult<f64> {
    let value = normalized_number(object, field, track_index)?;
    if value <= 0.0 {
        return Err(SdkError::invalid_input(format!(
            "InvalidTimeline: timeline.tracks[{track_index}].transform.{field} must be > 0.0"
        )));
    }
    Ok(value)
}
