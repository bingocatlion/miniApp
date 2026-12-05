use serde::{Deserialize, Serialize};

/// Stable identifier for a parsed animation asset.
pub type AnimationAssetId = String;

/// Stable identifier for one logical player instance.
pub type AnimationPlayerId = String;

/// Animation source format detected by the SDK.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationFormat {
    LottieJson,
    Tgs,
    Apng,
}

/// Playback state for one player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationPlaybackState {
    Stopped,
    Playing,
    Paused,
}

/// Render pixel format returned by animation backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationPixelFormat {
    Rgba8,
    Bgra8,
}

/// Input bytes and optional metadata used to load one animation.
#[derive(Debug, Clone)]
pub struct AnimationSource {
    pub bytes: Vec<u8>,
    pub cache_key_hint: Option<String>,
}

impl AnimationSource {
    /// Create an animation source from in-memory bytes.
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
            cache_key_hint: None,
        }
    }

    /// Attach a caller-provided key hint for diagnostics and renderer caches.
    pub fn with_cache_key_hint(mut self, hint: impl Into<String>) -> Self {
        self.cache_key_hint = Some(hint.into());
        self
    }
}

/// Metadata exposed by a loaded animation asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationMetadata {
    pub asset_id: AnimationAssetId,
    pub format: AnimationFormat,
    pub width: u32,
    pub height: u32,
    pub frame_count: u32,
    pub frame_rate: f32,
    pub duration_ms: u64,
    pub source_size_bytes: u64,
}

/// Options used when creating a player.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationPlayerOptions {
    pub width: u32,
    pub height: u32,
    pub loop_enabled: bool,
    pub speed: f32,
    pub initially_visible: bool,
    pub autoplay: bool,
}

impl Default for AnimationPlayerOptions {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            loop_enabled: true,
            speed: 1.0,
            initially_visible: false,
            autoplay: false,
        }
    }
}

/// Snapshot of one player instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationPlayerSnapshot {
    pub player_id: AnimationPlayerId,
    pub asset_id: AnimationAssetId,
    pub state: AnimationPlaybackState,
    pub visible: bool,
    pub current_frame: u32,
    pub width: u32,
    pub height: u32,
    pub loop_enabled: bool,
    pub speed: f32,
}

/// Rendered frame buffer returned to host integrations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationRenderFrame {
    pub asset_id: AnimationAssetId,
    pub frame_index: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: AnimationPixelFormat,
    pub bytes: Vec<u8>,
}

impl AnimationRenderFrame {
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }
}

/// Cache and scheduler limits for an animation manager.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationManagerConfig {
    pub max_parsed_assets: usize,
    pub max_frame_cache_bytes: usize,
    pub max_visible_players_per_tick: usize,
}

impl Default for AnimationManagerConfig {
    fn default() -> Self {
        Self {
            max_parsed_assets: 128,
            max_frame_cache_bytes: 32 * 1024 * 1024,
            max_visible_players_per_tick: 24,
        }
    }
}

/// Runtime cache counters for diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationCacheStats {
    pub parsed_assets: usize,
    pub frame_entries: usize,
    pub frame_cache_bytes: usize,
    pub frame_cache_hits: u64,
    pub frame_cache_misses: u64,
}
