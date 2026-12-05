//! Cross-platform Lottie and APNG playback control and caching.
//!
//! This module intentionally does not depend on UI frameworks, window systems
//! or render loops. Apps report visibility explicitly, and renderer backends
//! provide pixels for the current platform.

mod apng;
mod backend;
mod cache;
mod manager;
mod player;
#[cfg(feature = "animation-rlottie")]
mod rlottie_backend;
mod source;
mod types;

pub use backend::{
    AnimationRendererBackend, MockAnimationRendererBackend, WebAnimationRendererBackend,
};
pub use manager::AnimationManager;
pub use source::{is_tgs_bytes, prepare_animation_source, sha256_hex, PreparedAnimationSource};
pub use types::{
    AnimationAssetId, AnimationCacheStats, AnimationFormat, AnimationManagerConfig,
    AnimationMetadata, AnimationPixelFormat, AnimationPlaybackState, AnimationPlayerId,
    AnimationPlayerOptions, AnimationPlayerSnapshot, AnimationRenderFrame, AnimationSource,
};
