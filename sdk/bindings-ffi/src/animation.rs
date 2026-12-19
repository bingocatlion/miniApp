//! FFI wrapper for cross-platform Lottie and APNG playback control.

use std::sync::{Arc, Mutex};

use crate::error::FfiResult;
use mp_sdk_core::{
    AnimationManager as CoreAnimationManager, AnimationPlayerOptions, AnimationSource, SdkError,
};

/// JSON-first FFI wrapper around the SDK animation manager.
pub struct AnimationManager {
    inner: Arc<Mutex<CoreAnimationManager>>,
    #[cfg(feature = "host")]
    app_media: Option<mp_sdk_core::app_session::MediaClient>,
}

impl AnimationManager {
    /// Creates a standalone manager for a trusted native host.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(default_animation_manager())),
            #[cfg(feature = "host")]
            app_media: None,
        }
    }

    /// Creates a manager that retains the exact application launch grant.
    #[cfg(feature = "host")]
    pub(crate) fn for_app_media(media: mp_sdk_core::app_session::MediaClient) -> FfiResult<Self> {
        media.check_animation_access()?;
        Ok(Self {
            app_media: Some(media),
            ..Self::new()
        })
    }

    /// Loads encoded Lottie, TGS or APNG bytes and returns JSON metadata.
    pub fn load_animation_json(
        &self,
        bytes: Vec<u8>,
        cache_key_hint: Option<String>,
    ) -> FfiResult<String> {
        let source = match cache_key_hint {
            Some(hint) => AnimationSource::from_bytes(bytes).with_cache_key_hint(hint),
            None => AnimationSource::from_bytes(bytes),
        };
        let metadata = self
            .lock()?
            .load_animation(source)
            .map_err(crate::error::SdkError::from)?;
        serde_json::to_string(&metadata).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    pub fn create_player_json(
        &self,
        asset_id: String,
        options_json: Option<String>,
    ) -> FfiResult<String> {
        let options = match options_json {
            Some(value) if !value.trim().is_empty() => serde_json::from_str(&value)
                .map_err(|_err| crate::error::SdkError::invalid_input())?,
            _ => AnimationPlayerOptions::default(),
        };
        let snapshot = self
            .lock()?
            .create_player(&asset_id, options)
            .map_err(crate::error::SdkError::from)?;
        serde_json::to_string(&snapshot).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    pub fn get_player_json(&self, player_id: String) -> FfiResult<String> {
        let snapshot = self
            .lock()?
            .get_player(&player_id)
            .map_err(crate::error::SdkError::from)?;
        serde_json::to_string(&snapshot).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    pub fn play(&self, player_id: String) -> FfiResult<String> {
        self.snapshot_command(player_id, |manager, player_id| manager.play(player_id))
    }

    pub fn pause(&self, player_id: String) -> FfiResult<String> {
        self.snapshot_command(player_id, |manager, player_id| manager.pause(player_id))
    }

    pub fn stop(&self, player_id: String) -> FfiResult<String> {
        self.snapshot_command(player_id, |manager, player_id| manager.stop(player_id))
    }

    pub fn seek(&self, player_id: String, frame_index: u32) -> FfiResult<String> {
        self.snapshot_command(player_id, |manager, player_id| {
            manager.seek(player_id, frame_index)
        })
    }

    pub fn set_visible(&self, player_id: String, visible: bool) -> FfiResult<String> {
        self.snapshot_command(player_id, |manager, player_id| {
            manager.set_visible(player_id, visible)
        })
    }

    pub fn set_speed(&self, player_id: String, speed: f32) -> FfiResult<String> {
        self.snapshot_command(player_id, |manager, player_id| {
            manager.set_speed(player_id, speed)
        })
    }

    pub fn set_loop(&self, player_id: String, loop_enabled: bool) -> FfiResult<String> {
        self.snapshot_command(player_id, |manager, player_id| {
            manager.set_loop_enabled(player_id, loop_enabled)
        })
    }

    pub fn release_player(&self, player_id: String) -> FfiResult<()> {
        self.lock()?
            .release_player(&player_id)
            .map_err(crate::error::SdkError::from)
    }

    pub fn tick_visible_players_json(&self, delta_ms: u64) -> FfiResult<String> {
        let frames = self
            .lock()?
            .tick_visible_players(delta_ms)
            .map_err(crate::error::SdkError::from)?;
        serde_json::to_string(&frames).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    pub fn render_current_frame_json(&self, player_id: String) -> FfiResult<String> {
        let frame = self
            .lock()?
            .render_current_frame(&player_id)
            .map_err(crate::error::SdkError::from)?;
        serde_json::to_string(&frame).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    pub fn cache_stats_json(&self) -> FfiResult<String> {
        let stats = self.lock()?.cache_stats();
        serde_json::to_string(&stats).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    pub fn runtime_info_json(&self) -> FfiResult<String> {
        self.check_access()?;
        serde_json::to_string(&runtime_info()).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    pub fn clear_frame_cache(&self) -> FfiResult<()> {
        self.lock()?.clear_frame_cache();
        Ok(())
    }

    fn snapshot_command(
        &self,
        player_id: String,
        f: impl FnOnce(
            &mut CoreAnimationManager,
            &str,
        ) -> Result<mp_sdk_core::AnimationPlayerSnapshot, SdkError>,
    ) -> FfiResult<String> {
        let mut manager = self.lock()?;
        let snapshot = f(&mut manager, &player_id).map_err(crate::error::SdkError::from)?;
        serde_json::to_string(&snapshot).map_err(|err| {
            let _ = err;
            crate::error::SdkError::serialization_error()
        })
    }

    /// Revalidates a launch-scoped manager while leaving native-only managers independent.
    fn check_access(&self) -> FfiResult<()> {
        #[cfg(feature = "host")]
        if let Some(media) = &self.app_media {
            media.check_animation_access()?;
        }
        Ok(())
    }

    /// Serializes operations and checks the launch after waiting for other calls.
    fn lock(&self) -> FfiResult<std::sync::MutexGuard<'_, CoreAnimationManager>> {
        let manager = self
            .inner
            .lock()
            .map_err(|_| crate::error::SdkError::internal())?;
        self.check_access()?;
        Ok(manager)
    }
}

fn default_animation_manager() -> CoreAnimationManager {
    CoreAnimationManager::default()
}

fn runtime_info() -> serde_json::Value {
    serde_json::json!({
        "renderer_backend": "mock",
        "apng_renderer_backend": "png",
        "animation_rlottie_enabled": false,
        "native_renderer": false,
        "degraded_reason": "animation-rlottie feature is not linked for this SDK build",
    })
}
