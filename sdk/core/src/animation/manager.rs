use std::collections::HashMap;
use std::sync::Arc;

use uuid::Uuid;

use crate::{SdkError, SdkResult};

use super::backend::{AnimationRendererBackend, MockAnimationRendererBackend};
use super::cache::{AnimationFrameCache, FrameCacheKey};
use super::player::AnimationPlayer;
use super::source::{prepare_animation_source, PreparedAnimationSource};
use super::types::{
    AnimationAssetId, AnimationCacheStats, AnimationManagerConfig, AnimationMetadata,
    AnimationPixelFormat, AnimationPlayerId, AnimationPlayerOptions, AnimationPlayerSnapshot,
    AnimationRenderFrame, AnimationSource,
};

/// Cross-platform animation manager for TGS/Lottie playback.
pub struct AnimationManager {
    config: AnimationManagerConfig,
    backend: Arc<dyn AnimationRendererBackend>,
    assets: HashMap<AnimationAssetId, AnimationMetadata>,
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
            asset_lru: Vec::new(),
            players: HashMap::new(),
        }
    }

    /// Load a Lottie JSON or TGS resource and return its metadata.
    pub fn load_animation(&mut self, source: AnimationSource) -> SdkResult<AnimationMetadata> {
        let (metadata, _) = self.load_animation_prepared(source)?;
        Ok(metadata)
    }

    /// Load an animation and return both metadata and normalized Lottie JSON.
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
        let prepared = prepare_animation_source(source)?;
        if let Some(existing) = self.assets.get(&prepared.source_hash).cloned() {
            self.touch_asset(&existing.asset_id);
            return Ok((existing, prepared));
        }

        let metadata = self.backend.load(
            &prepared.source_hash,
            prepared.format,
            &prepared.json,
            prepared.source_size_bytes,
        )?;
        self.assets
            .insert(prepared.source_hash.clone(), metadata.clone());
        self.touch_asset(&prepared.source_hash);
        self.evict_parsed_assets(Some(&prepared.source_hash));
        Ok((metadata, prepared))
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
            let (asset_id, frame_count, frame_rate) = {
                let player = self.player(&player_id)?;
                let asset = self.asset(&player.asset_id)?;
                (asset.asset_id.clone(), asset.frame_count, asset.frame_rate)
            };

            let changed = {
                let player = self.player_mut(&player_id)?;
                player.advance(delta_ms, frame_count, frame_rate)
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
        let frame = self.backend.render_frame(
            &player.asset_id,
            player.current_frame,
            player.width,
            player.height,
            pixel_format,
        )?;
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

    /// Evicts idle assets oldest first, keeping the current load available to create a player.
    fn evict_parsed_assets(&mut self, keep_asset: Option<&str>) {
        while self.assets.len() > self.config.max_parsed_assets {
            let Some(index) = self.asset_lru.iter().position(|candidate| {
                Some(candidate.as_str()) != keep_asset
                    && self
                        .players
                        .values()
                        .all(|player| player.asset_id != *candidate)
            }) else {
                break;
            };
            let asset_id = self.asset_lru.remove(index);
            self.assets.remove(&asset_id);
            let _ = self.backend.release_asset(&asset_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL_LOTTIE: &[u8] =
        br#"{"v":"5.7.0","w":32,"h":16,"fr":30,"ip":0,"op":60,"layers":[]}"#;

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
