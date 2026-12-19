use std::collections::HashMap;
use std::sync::Arc;

use uuid::Uuid;

use crate::{SdkError, SdkResult};

use super::apng::{ApngAnimation, MAX_APNG_BYTES, PNG_SIGNATURE};
use super::backend::{AnimationRendererBackend, MockAnimationRendererBackend};
use super::cache::{AnimationFrameCache, FrameCacheKey};
use super::player::AnimationPlayer;
use super::source::{prepare_animation_source, sha256_hex, PreparedAnimationSource};
use super::types::{
    AnimationAssetId, AnimationCacheStats, AnimationFormat, AnimationManagerConfig,
    AnimationMetadata, AnimationPixelFormat, AnimationPlayerId, AnimationPlayerOptions,
    AnimationPlayerSnapshot, AnimationRenderFrame, AnimationSource,
};

/// Cross-platform animation manager for Lottie (including TGS) and APNG playback.
pub struct AnimationManager {
    config: AnimationManagerConfig,
    backend: Arc<dyn AnimationRendererBackend>,
    assets: HashMap<AnimationAssetId, AnimationMetadata>,
    apng: HashMap<AnimationAssetId, ApngAnimation>,
    apng_bytes: usize,
    asset_lru: Vec<AnimationAssetId>,
    players: HashMap<AnimationPlayerId, AnimationPlayer>,
    frame_cache: AnimationFrameCache,
}

impl Default for AnimationManager {
    fn default() -> Self {
        Self::new(
            AnimationManagerConfig::default(),
            Arc::new(MockAnimationRendererBackend),
        )
    }
}

impl AnimationManager {
    pub fn new(config: AnimationManagerConfig, backend: Arc<dyn AnimationRendererBackend>) -> Self {
        Self {
            frame_cache: AnimationFrameCache::new(config.max_frame_cache_bytes),
            config,
            backend,
            assets: HashMap::new(),
            apng: HashMap::new(),
            apng_bytes: 0,
            asset_lru: Vec::new(),
            players: HashMap::new(),
        }
    }

    /// Load a Lottie or APNG resource and return its metadata.
    pub fn load_animation(&mut self, source: AnimationSource) -> SdkResult<AnimationMetadata> {
        let (metadata, _) = self.load_animation_prepared(source)?;
        Ok(metadata)
    }

    /// Load an animation and return its metadata and source details. APNG carries no Lottie JSON.
    pub fn load_animation_with_source(
        &mut self,
        source: AnimationSource,
    ) -> SdkResult<(AnimationMetadata, PreparedAnimationSource)> {
        self.load_animation_prepared(source)
    }

    fn load_animation_prepared(
        &mut self,
        source: AnimationSource,
    ) -> SdkResult<(AnimationMetadata, PreparedAnimationSource)> {
        if source.bytes.starts_with(PNG_SIGNATURE) {
            return self.load_apng(source);
        }
        let prepared = prepare_animation_source(source)?;
        if let Some(existing) = self.cached_metadata(&prepared.source_hash) {
            return Ok((existing, prepared));
        }

        let metadata = self.backend.load(
            &prepared.source_hash,
            prepared.format,
            &prepared.json,
            prepared.source_size_bytes,
        )?;
        self.insert_metadata(&prepared.source_hash, &metadata);
        Ok((metadata, prepared))
    }

    /// Decodes APNG in the SDK and keeps it out of the Lottie renderer interface.
    fn load_apng(
        &mut self,
        source: AnimationSource,
    ) -> SdkResult<(AnimationMetadata, PreparedAnimationSource)> {
        let prepared = PreparedAnimationSource {
            source_hash: sha256_hex(&source.bytes),
            format: AnimationFormat::Apng,
            json: Vec::new(),
            source_size_bytes: source.bytes.len() as u64,
            cache_key_hint: source.cache_key_hint,
        };
        if let Some(existing) = self.cached_metadata(&prepared.source_hash) {
            return Ok((existing, prepared));
        }

        let animation = ApngAnimation::decode(&source.bytes)?;
        let metadata = animation.metadata(prepared.source_hash.clone(), prepared.source_size_bytes);
        self.reserve_apng_bytes(animation.decoded_bytes)?;
        self.apng_bytes += animation.decoded_bytes;
        self.apng.insert(metadata.asset_id.clone(), animation);
        self.insert_metadata(&prepared.source_hash, &metadata);
        tracing::debug!(
            width = metadata.width,
            height = metadata.height,
            frames = metadata.frame_count,
            "loaded APNG animation"
        );
        Ok((metadata, prepared))
    }

    /// Refreshes the LRU entry on a content-addressed asset hit.
    fn cached_metadata(&mut self, asset_id: &str) -> Option<AnimationMetadata> {
        let metadata = self.assets.get(asset_id)?.clone();
        self.touch_asset(asset_id);
        Some(metadata)
    }

    /// Records a successful load before applying the existing idle-asset count limit.
    fn insert_metadata(&mut self, asset_id: &str, metadata: &AnimationMetadata) {
        self.assets.insert(asset_id.to_string(), metadata.clone());
        self.touch_asset(asset_id);
        self.evict_parsed_assets(Some(asset_id));
    }

    /// Create one player instance for an already loaded animation.
    pub fn create_player(
        &mut self,
        asset_id: &str,
        options: AnimationPlayerOptions,
    ) -> SdkResult<AnimationPlayerSnapshot> {
        let metadata = self.asset(asset_id)?.clone();
        let player_id = Uuid::new_v4().to_string();
        let player = AnimationPlayer::new(
            player_id.clone(),
            asset_id.to_string(),
            options,
            metadata.width,
            metadata.height,
        );
        if metadata.format == AnimationFormat::Apng {
            ApngAnimation::check_size(player.width, player.height)?;
        }
        let snapshot = player.snapshot();
        self.players.insert(player_id, player);
        Ok(snapshot)
    }

    pub fn get_player(&self, player_id: &str) -> SdkResult<AnimationPlayerSnapshot> {
        self.player(player_id).map(AnimationPlayer::snapshot)
    }

    pub fn play(&mut self, player_id: &str) -> SdkResult<AnimationPlayerSnapshot> {
        let player = self.player_mut(player_id)?;
        player.play();
        Ok(player.snapshot())
    }

    pub fn pause(&mut self, player_id: &str) -> SdkResult<AnimationPlayerSnapshot> {
        let player = self.player_mut(player_id)?;
        player.pause();
        Ok(player.snapshot())
    }

    pub fn stop(&mut self, player_id: &str) -> SdkResult<AnimationPlayerSnapshot> {
        let player = self.player_mut(player_id)?;
        player.stop();
        Ok(player.snapshot())
    }

    pub fn seek(
        &mut self,
        player_id: &str,
        frame_index: u32,
    ) -> SdkResult<AnimationPlayerSnapshot> {
        let frame_count = {
            let player = self.player(player_id)?;
            self.asset(&player.asset_id)?.frame_count
        };
        let player = self.player_mut(player_id)?;
        player.seek(frame_index, frame_count);
        Ok(player.snapshot())
    }

    pub fn set_visible(
        &mut self,
        player_id: &str,
        visible: bool,
    ) -> SdkResult<AnimationPlayerSnapshot> {
        let player = self.player_mut(player_id)?;
        player.set_visible(visible);
        Ok(player.snapshot())
    }

    pub fn set_loop_enabled(
        &mut self,
        player_id: &str,
        loop_enabled: bool,
    ) -> SdkResult<AnimationPlayerSnapshot> {
        let player = self.player_mut(player_id)?;
        player.set_loop_enabled(loop_enabled);
        Ok(player.snapshot())
    }

    pub fn set_speed(&mut self, player_id: &str, speed: f32) -> SdkResult<AnimationPlayerSnapshot> {
        let player = self.player_mut(player_id)?;
        player.set_speed(speed);
        Ok(player.snapshot())
    }

    /// Releases a player and makes its asset available for eviction.
    pub fn release_player(&mut self, player_id: &str) -> SdkResult<()> {
        self.players.remove(player_id).ok_or_else(|| {
            SdkError::invalid_input(format!("animation player not found: {player_id}"))
        })?;
        self.evict_parsed_assets(None);
        Ok(())
    }

    /// Advance visible playing players and render frames for players whose frame changed.
    pub fn tick_visible_players(&mut self, delta_ms: u64) -> SdkResult<Vec<AnimationRenderFrame>> {
        let player_ids: Vec<String> = self
            .players
            .values()
            .filter(|player| player.should_tick())
            .take(self.config.max_visible_players_per_tick)
            .map(|player| player.player_id.clone())
            .collect();

        let mut rendered = Vec::new();
        for player_id in player_ids {
            let asset = self.asset(&self.player(&player_id)?.asset_id)?;
            let (asset_id, frame_count, frame_rate) =
                (asset.asset_id.clone(), asset.frame_count, asset.frame_rate);
            let Some(player) = self.players.get_mut(&player_id) else {
                continue;
            };
            let changed = match self.apng.get(&asset_id) {
                Some(animation) => player.advance_timed(delta_ms, &animation.frame_ends_us),
                None => player.advance(delta_ms, frame_count, frame_rate),
            };
            if !changed {
                continue;
            }

            let player = self.player(&player_id)?.clone();
            let frame = self.render_frame_for_player(&player)?;
            self.touch_asset(&asset_id);
            rendered.push(frame);
        }
        Ok(rendered)
    }

    pub fn render_current_frame(&mut self, player_id: &str) -> SdkResult<AnimationRenderFrame> {
        let player = self.player(player_id)?.clone();
        self.render_frame_for_player(&player)
    }

    pub fn clear_frame_cache(&mut self) {
        self.frame_cache.clear();
    }

    pub fn cache_stats(&self) -> AnimationCacheStats {
        let mut stats = self.frame_cache.stats();
        stats.parsed_assets = self.assets.len();
        stats
    }

    /// Reports which renderer owns an already loaded asset.
    pub fn asset_format(&self, asset_id: &str) -> Option<AnimationFormat> {
        self.assets.get(asset_id).map(|metadata| metadata.format)
    }

    fn render_frame_for_player(
        &mut self,
        player: &AnimationPlayer,
    ) -> SdkResult<AnimationRenderFrame> {
        let pixel_format = AnimationPixelFormat::Rgba8;
        let key = FrameCacheKey {
            asset_id: player.asset_id.clone(),
            frame_index: player.current_frame,
            width: player.width,
            height: player.height,
            pixel_format,
        };
        if let Some(frame) = self.frame_cache.get(&key) {
            return Ok(frame);
        }
        let frame = match self.apng.get(&player.asset_id) {
            Some(animation) => animation.render(
                player.asset_id.clone(),
                player.current_frame,
                player.width,
                player.height,
            )?,
            None => self.backend.render_frame(
                &player.asset_id,
                player.current_frame,
                player.width,
                player.height,
                pixel_format,
            )?,
        };
        self.frame_cache.insert(key, frame.clone());
        Ok(frame)
    }

    fn asset(&self, asset_id: &str) -> SdkResult<&AnimationMetadata> {
        self.assets.get(asset_id).ok_or_else(|| {
            SdkError::invalid_input(format!("animation asset not found: {asset_id}"))
        })
    }

    fn player(&self, player_id: &str) -> SdkResult<&AnimationPlayer> {
        self.players.get(player_id).ok_or_else(|| {
            SdkError::invalid_input(format!("animation player not found: {player_id}"))
        })
    }

    fn player_mut(&mut self, player_id: &str) -> SdkResult<&mut AnimationPlayer> {
        self.players.get_mut(player_id).ok_or_else(|| {
            SdkError::invalid_input(format!("animation player not found: {player_id}"))
        })
    }

    fn touch_asset(&mut self, asset_id: &str) {
        self.asset_lru.retain(|candidate| candidate != asset_id);
        self.asset_lru.push(asset_id.to_string());
    }

    /// Makes room for the new APNG without evicting anything if all the usable space is pinned.
    fn reserve_apng_bytes(&mut self, incoming_bytes: usize) -> SdkResult<()> {
        let mut excess = (self.apng_bytes + incoming_bytes).saturating_sub(MAX_APNG_BYTES);
        if excess == 0 {
            return Ok(());
        }
        let mut evictions = Vec::new();
        for asset_id in &self.asset_lru {
            let Some(animation) = self.apng.get(asset_id).filter(|_| self.is_idle(asset_id)) else {
                continue;
            };
            evictions.push(asset_id.clone());
            excess = excess.saturating_sub(animation.decoded_bytes);
            if excess == 0 {
                break;
            }
        }
        if excess != 0 {
            return Err(SdkError::invalid_input("APNG decoded buffer limit reached"));
        }
        for asset_id in evictions {
            self.asset_lru.retain(|entry| entry != &asset_id);
            self.remove_asset(&asset_id);
        }
        Ok(())
    }

    /// Checks whether the decoded source can be discarded without disrupting playback.
    fn is_idle(&self, asset_id: &str) -> bool {
        self.players
            .values()
            .all(|player| player.asset_id != asset_id)
    }

    /// Releases the decoded source from its owning renderer or APNG budget.
    fn remove_asset(&mut self, asset_id: &str) {
        self.assets.remove(asset_id);
        if let Some(animation) = self.apng.remove(asset_id) {
            self.apng_bytes -= animation.decoded_bytes;
        } else {
            let _ = self.backend.release_asset(asset_id);
        }
    }

    /// Evicts idle assets oldest first, keeping the current load available to create a player.
    fn evict_parsed_assets(&mut self, keep_asset: Option<&str>) {
        while self.assets.len() > self.config.max_parsed_assets {
            let Some(index) = self.asset_lru.iter().position(|candidate| {
                Some(candidate.as_str()) != keep_asset && self.is_idle(candidate)
            }) else {
                break;
            };
            let asset_id = self.asset_lru.remove(index);
            self.remove_asset(&asset_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL_LOTTIE: &[u8] =
        br#"{"v":"5.7.0","w":32,"h":16,"fr":30,"ip":0,"op":60,"layers":[]}"#;

    const VARIABLE_DELAY_APNG: &[u8] =
        include_bytes!("../../tests/fixtures/media/apng-variable-delay.png");

    /// APNG plays its decoded canvas at each encoded delay, including blend and disposal.
    #[test]
    fn renders_apng_using_encoded_frame_delays() {
        let mut manager = AnimationManager::default();
        let metadata = manager
            .load_animation(AnimationSource::from_bytes(VARIABLE_DELAY_APNG))
            .expect("valid three-frame APNG");
        assert_eq!(serde_json::to_value(metadata.format).unwrap(), "apng");
        assert_eq!(
            (metadata.width, metadata.height, metadata.frame_count),
            (2, 1, 3)
        );
        assert_eq!(metadata.duration_ms, 225);
        let player = manager
            .create_player(
                &metadata.asset_id,
                AnimationPlayerOptions {
                    initially_visible: true,
                    autoplay: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let first = manager.render_current_frame(&player.player_id).unwrap();
        assert_eq!(first.bytes, [255, 0, 0, 255, 0, 255, 0, 64]);
        assert!(manager.tick_visible_players(49).unwrap().is_empty());
        let second = manager.tick_visible_players(1).unwrap().remove(0);
        assert_eq!(second.frame_index, 1);
        assert_eq!(second.bytes, [255, 0, 0, 255, 0, 0, 255, 128]);
        assert!(manager.tick_visible_players(149).unwrap().is_empty());
        let third = manager.tick_visible_players(1).unwrap().remove(0);
        assert_eq!(third.frame_index, 2);
        assert_eq!(third.bytes, [127, 0, 128, 255, 0, 0, 0, 0]);
        assert!(manager.tick_visible_players(24).unwrap().is_empty());
        assert_eq!(manager.tick_visible_players(1).unwrap(), [first]);
    }

    /// Seeking and a non-looping player honor the selected source frame duration at custom speed.
    #[test]
    fn stops_nonlooping_apng_on_the_last_canvas_after_seek() {
        use super::super::types::AnimationPlaybackState;

        let mut manager = AnimationManager::default();
        let metadata = manager
            .load_animation(AnimationSource::from_bytes(VARIABLE_DELAY_APNG))
            .unwrap();
        let player = manager
            .create_player(
                &metadata.asset_id,
                AnimationPlayerOptions {
                    loop_enabled: false,
                    speed: 2.0,
                    initially_visible: true,
                    autoplay: true,
                    ..Default::default()
                },
            )
            .unwrap();
        manager.seek(&player.player_id, 1).unwrap();
        assert!(manager.tick_visible_players(74).unwrap().is_empty());
        assert_eq!(manager.tick_visible_players(1).unwrap()[0].frame_index, 2);
        manager.tick_visible_players(13).unwrap();
        let stopped = manager.get_player(&player.player_id).unwrap();
        assert_eq!(stopped.state, AnimationPlaybackState::Stopped);
        assert_eq!(stopped.current_frame, 2);
        assert!(manager.tick_visible_players(1000).unwrap().is_empty());
    }

    /// The decoded budget preserves an active animation and reclaims it when its player releases it.
    #[test]
    fn protects_pinned_apng_decoded_frames_from_budget_eviction() {
        let mut manager = AnimationManager::default();
        let metadata = manager
            .load_animation(AnimationSource::from_bytes(VARIABLE_DELAY_APNG))
            .unwrap();
        let player = manager
            .create_player(&metadata.asset_id, Default::default())
            .unwrap();
        let before = manager.apng_bytes;
        assert_eq!(before, 3 * 2 * 4);
        assert!(manager.reserve_apng_bytes(MAX_APNG_BYTES).is_err());
        assert_eq!(manager.apng_bytes, before);
        manager.release_player(&player.player_id).unwrap();
        manager.reserve_apng_bytes(MAX_APNG_BYTES).unwrap();
        assert_eq!(manager.apng_bytes, 0);
        assert!(manager.asset(&metadata.asset_id).is_err());
    }

    #[test]
    fn loads_animation_and_shares_asset_by_hash() {
        let mut manager = AnimationManager::default();
        let first = manager
            .load_animation(AnimationSource::from_bytes(MINIMAL_LOTTIE))
            .unwrap();
        let second = manager
            .load_animation(AnimationSource::from_bytes(MINIMAL_LOTTIE))
            .unwrap();

        assert_eq!(first.asset_id, second.asset_id);
        assert_eq!(manager.cache_stats().parsed_assets, 1);
    }

    #[test]
    fn only_visible_players_tick() {
        let mut manager = AnimationManager::default();
        let asset = manager
            .load_animation(AnimationSource::from_bytes(MINIMAL_LOTTIE))
            .unwrap();
        let player = manager
            .create_player(
                &asset.asset_id,
                AnimationPlayerOptions {
                    autoplay: true,
                    initially_visible: false,
                    ..AnimationPlayerOptions::default()
                },
            )
            .unwrap();

        assert!(manager.tick_visible_players(1000).unwrap().is_empty());
        manager.set_visible(&player.player_id, true).unwrap();
        assert!(!manager.tick_visible_players(34).unwrap().is_empty());
    }

    #[test]
    fn render_current_frame_uses_frame_cache() {
        let mut manager = AnimationManager::default();
        let asset = manager
            .load_animation(AnimationSource::from_bytes(MINIMAL_LOTTIE))
            .unwrap();
        let player = manager
            .create_player(&asset.asset_id, AnimationPlayerOptions::default())
            .unwrap();

        let first = manager.render_current_frame(&player.player_id).unwrap();
        let second = manager.render_current_frame(&player.player_id).unwrap();
        assert_eq!(first, second);
        assert_eq!(manager.cache_stats().frame_cache_hits, 1);
    }

    #[test]
    fn evicts_the_oldest_unused_asset_even_when_the_first_asset_is_playing() {
        let mut manager = AnimationManager::new(
            AnimationManagerConfig {
                max_parsed_assets: 2,
                ..AnimationManagerConfig::default()
            },
            Arc::new(MockAnimationRendererBackend),
        );
        let pinned = manager
            .load_animation(AnimationSource::from_bytes(MINIMAL_LOTTIE))
            .unwrap();
        let player = manager
            .create_player(
                &pinned.asset_id,
                AnimationPlayerOptions {
                    autoplay: true,
                    initially_visible: true,
                    ..AnimationPlayerOptions::default()
                },
            )
            .unwrap();
        let unused = manager
            .load_animation(AnimationSource::from_bytes(br#"{"w":16,"h":16}"#))
            .unwrap();
        let incoming = manager
            .load_animation(AnimationSource::from_bytes(br#"{"w":24,"h":16}"#))
            .unwrap();

        assert_eq!(manager.cache_stats().parsed_assets, 2);
        assert!(manager
            .create_player(&unused.asset_id, AnimationPlayerOptions::default())
            .is_err());
        manager
            .create_player(&incoming.asset_id, AnimationPlayerOptions::default())
            .unwrap();
        assert_eq!(
            manager
                .render_current_frame(&player.player_id)
                .unwrap()
                .asset_id,
            pinned.asset_id
        );
    }

    #[test]
    fn releasing_a_player_evicts_its_asset_when_over_capacity() {
        let mut manager = AnimationManager::new(
            AnimationManagerConfig {
                max_parsed_assets: 1,
                ..AnimationManagerConfig::default()
            },
            Arc::new(MockAnimationRendererBackend),
        );
        let pinned = manager
            .load_animation(AnimationSource::from_bytes(MINIMAL_LOTTIE))
            .unwrap();
        let player = manager
            .create_player(&pinned.asset_id, AnimationPlayerOptions::default())
            .unwrap();
        let incoming = manager
            .load_animation(AnimationSource::from_bytes(br#"{"w":16,"h":16}"#))
            .unwrap();
        assert_eq!(manager.cache_stats().parsed_assets, 2);

        manager.release_player(&player.player_id).unwrap();
        assert_eq!(manager.cache_stats().parsed_assets, 1);
        assert!(manager.asset(&pinned.asset_id).is_err());
        assert!(manager.asset(&incoming.asset_id).is_ok());
    }
}
