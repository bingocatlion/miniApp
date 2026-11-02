use super::types::{
    AnimationAssetId, AnimationPlaybackState, AnimationPlayerId, AnimationPlayerOptions,
    AnimationPlayerSnapshot,
};

#[derive(Debug, Clone)]
pub struct AnimationPlayer {
    pub player_id: AnimationPlayerId,
    pub asset_id: AnimationAssetId,
    pub state: AnimationPlaybackState,
    pub visible: bool,
    pub current_frame: u32,
    pub width: u32,
    pub height: u32,
    pub loop_enabled: bool,
    pub speed: f32,
    frame_accumulator_ms: f32,
}

impl AnimationPlayer {
    pub fn new(
        player_id: AnimationPlayerId,
        asset_id: AnimationAssetId,
        options: AnimationPlayerOptions,
        default_width: u32,
        default_height: u32,
    ) -> Self {
        Self {
            player_id,
            asset_id,
            state: if options.autoplay {
                AnimationPlaybackState::Playing
            } else {
                AnimationPlaybackState::Stopped
            },
            visible: options.initially_visible,
            current_frame: 0,
            width: if options.width == 0 {
                default_width
            } else {
                options.width
            },
            height: if options.height == 0 {
                default_height
            } else {
                options.height
            },
            loop_enabled: options.loop_enabled,
            speed: options.speed.max(0.0),
            frame_accumulator_ms: 0.0,
        }
    }

    pub fn play(&mut self) {
        self.state = AnimationPlaybackState::Playing;
    }

    pub fn pause(&mut self) {
        if self.state == AnimationPlaybackState::Playing {
            self.state = AnimationPlaybackState::Paused;
        }
    }

    pub fn stop(&mut self) {
        self.state = AnimationPlaybackState::Stopped;
        self.current_frame = 0;
        self.frame_accumulator_ms = 0.0;
    }

    pub fn seek(&mut self, frame_index: u32, frame_count: u32) {
        self.current_frame = frame_index.min(frame_count.saturating_sub(1));
        self.frame_accumulator_ms = 0.0;
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn set_loop_enabled(&mut self, loop_enabled: bool) {
        self.loop_enabled = loop_enabled;
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.max(0.0);
    }

    pub fn should_tick(&self) -> bool {
        self.visible && self.state == AnimationPlaybackState::Playing && self.speed > 0.0
    }

    pub fn advance(&mut self, delta_ms: u64, frame_count: u32, frame_rate: f32) -> bool {
        if !self.should_tick() || frame_count <= 1 {
            return false;
        }
        let frame_duration_ms = 1000.0 / frame_rate.max(1.0);
        self.frame_accumulator_ms += delta_ms as f32 * self.speed;

        let mut changed = false;
        while self.frame_accumulator_ms >= frame_duration_ms {
            self.frame_accumulator_ms -= frame_duration_ms;
            let next = self.current_frame + 1;
            if next >= frame_count {
                if self.loop_enabled {
                    self.current_frame = 0;
                } else {
                    self.current_frame = frame_count - 1;
                    self.state = AnimationPlaybackState::Stopped;
                    self.frame_accumulator_ms = 0.0;
                    return true;
                }
            } else {
                self.current_frame = next;
            }
            changed = true;
        }
        changed
    }

    pub fn snapshot(&self) -> AnimationPlayerSnapshot {
        AnimationPlayerSnapshot {
            player_id: self.player_id.clone(),
            asset_id: self.asset_id.clone(),
            state: self.state,
            visible: self.visible,
            current_frame: self.current_frame,
            width: self.width,
            height: self.height,
            loop_enabled: self.loop_enabled,
            speed: self.speed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invisible_players_do_not_advance() {
        let mut player = AnimationPlayer::new(
            "p1".to_string(),
            "a1".to_string(),
            AnimationPlayerOptions {
                autoplay: true,
                initially_visible: false,
                ..AnimationPlayerOptions::default()
            },
            64,
            64,
        );
        assert!(!player.advance(1000, 30, 30.0));
        assert_eq!(player.current_frame, 0);
    }

    #[test]
    fn visible_playing_players_advance() {
        let mut player = AnimationPlayer::new(
            "p1".to_string(),
            "a1".to_string(),
            AnimationPlayerOptions {
                autoplay: true,
                initially_visible: true,
                ..AnimationPlayerOptions::default()
            },
            64,
            64,
        );
        assert!(player.advance(34, 30, 30.0));
        assert_eq!(player.current_frame, 1);
    }
}
