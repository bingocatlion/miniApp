//! Media processing engine and task primitives.
//!
//! Native builds can enable `ffmpeg-linked` to decode/transcode through the
//! linked FFmpeg C API. Default and WASM builds keep the public API available
//! while reporting an explicit unsupported engine.

pub mod composition;
#[cfg(all(feature = "file", not(target_arch = "wasm32")))]
pub(crate) mod image_processing;
mod types;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
pub(crate) mod webm;

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
pub mod ffmpeg;

pub use types::{MediaTask, MediaTaskInput, MediaTaskRequest, MediaTaskStatus};

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
pub fn ffmpeg_probe_json() -> String {
    ffmpeg::probe_json()
}

#[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
pub fn ffmpeg_probe_json() -> String {
    serde_json::json!({
        "linked": false,
        "engine": "none",
        "has_vp9_decoder": false,
        "has_h264_encoder": false,
        "has_aac_encoder": false,
        "platform": std::env::consts::OS,
        "reason": "native FFmpeg media processing requires the ffmpeg-linked feature",
    })
    .to_string()
}

#[cfg(all(feature = "ffmpeg-linked", not(target_arch = "wasm32")))]
pub fn unsupported_message() -> String {
    "media operation is not implemented by the linked FFmpeg engine".to_string()
}

/// Reports an execution capability that this SDK or device does not have.
pub(crate) fn unsupported_error(message: impl Into<String>) -> crate::SdkError {
    crate::SdkError::api_failure(9016, message.into())
}

#[cfg(not(all(feature = "ffmpeg-linked", not(target_arch = "wasm32"))))]
pub fn unsupported_message() -> String {
    "native FFmpeg media processing requires ffmpeg-linked".to_string()
}
