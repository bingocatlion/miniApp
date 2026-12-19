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
    frame_remainder: f64,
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
            speed: playback_speed(options.speed),
            frame_remainder: 0.0,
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
        self.frame_remainder = 0.0;
    }

    pub fn seek(&mut self, frame_index: u32, frame_count: u32) {
        self.current_frame = frame_index.min(frame_count.saturating_sub(1));
        self.frame_remainder = 0.0;
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn set_loop_enabled(&mut self, loop_enabled: bool) {
        self.loop_enabled = loop_enabled;
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = playback_speed(speed);
    }

    pub fn should_tick(&self) -> bool {
        self.visible && self.state == AnimationPlaybackState::Playing && self.speed > 0.0
    }

    /// Advances in constant time and retains a partial frame for the next tick.
    pub fn advance(&mut self, delta_ms: u64, frame_count: u32, frame_rate: f32) -> bool {
        if !self.should_tick() || frame_count <= 1 {
            return false;
        }
        // Keep thousandths of a frame so exact FPS boundaries survive millisecond ticks.
        const FRAME_SCALE: f64 = 1000.0;
        let elapsed = self.frame_remainder
            + delta_ms as f64 * f64::from(self.speed) * f64::from(frame_rate.max(1.0));
        if !elapsed.is_finite() {
            return false;
        }
        self.frame_remainder = elapsed % FRAME_SCALE;
        if elapsed < FRAME_SCALE {
            return false;
        }

        if self.loop_enabled {
            let loop_span = FRAME_SCALE * f64::from(frame_count);
            let offset = (elapsed % loop_span / FRAME_SCALE).floor() as u64;
            self.current_frame =
                ((u64::from(self.current_frame) + offset) % u64::from(frame_count)) as u32;
        } else if elapsed >= FRAME_SCALE * f64::from(frame_count.saturating_sub(self.current_frame))
        {
            self.current_frame = frame_count - 1;
            self.state = AnimationPlaybackState::Stopped;
            self.frame_remainder = 0.0;
        } else {
            self.current_frame += (elapsed / FRAME_SCALE).floor() as u32;
        }
        true
    }

    /// Advances on a variable-delay timeline and locates the new frame by its source end time.
    pub(super) fn advance_timed(&mut self, delta_ms: u64, frame_ends_us: &[u64]) -> bool {
        let previous = self.current_frame as usize;
        let start_us = previous
            .checked_sub(1)
            .map_or(0, |index| frame_ends_us[index]);
        let duration = frame_ends_us[frame_ends_us.len() - 1] as f64;
        let elapsed = start_us as f64
            + self.frame_remainder
            + delta_ms as f64 * 1000.0 * f64::from(self.speed);
        if !self.loop_enabled && elapsed >= duration {
            self.current_frame = (frame_ends_us.len() - 1) as u32;
            self.state = AnimationPlaybackState::Stopped;
            self.frame_remainder = 0.0;
            return true;
        }

        let position = elapsed % duration;
        let frame = frame_ends_us.partition_point(|&end| end as f64 <= position);
        let frame_start = frame.checked_sub(1).map_or(0, |index| frame_ends_us[index]);
        self.frame_remainder = position - frame_start as f64;
        self.current_frame = frame as u32;
        frame != previous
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

/// Pauses the clock for speeds that cannot represent a finite forward rate.
fn playback_speed(speed: f32) -> f32 {
    if speed.is_finite() {
        speed.max(0.0)
    } else {
        0.0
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

    #[test]
    fn elapsed_seconds_advance_the_exact_number_of_frames() {
        let mut player = AnimationPlayer::new(
            "player".into(),
            "asset".into(),
            AnimationPlayerOptions {
                autoplay: true,
                initially_visible: true,
                ..AnimationPlayerOptions::default()
            },
            32,
            32,
        );

        assert!(player.advance(1000, 60, 24.0));
        assert_eq!(player.current_frame, 24);
    }

    #[test]
    fn a_long_tick_wraps_and_retains_the_remaining_time() {
        let mut player = AnimationPlayer::new(
            "player".into(),
            "asset".into(),
            AnimationPlayerOptions {
                autoplay: true,
                initially_visible: true,
                ..AnimationPlayerOptions::default()
            },
            32,
            32,
        );
        let frame_count = 37;
        let elapsed = 3_600_025;
        let expected = ((elapsed * 24 / 1000) % u64::from(frame_count)) as u32;
        assert!(player.advance(elapsed, frame_count, 24.0));
        assert_eq!(player.current_frame, expected);
        assert!(player.advance(17, frame_count, 24.0));
        assert_eq!(player.current_frame, (expected + 1) % frame_count);

        player.set_loop_enabled(false);
        assert!(player.advance(elapsed, frame_count, 24.0));
        assert_eq!(player.current_frame, frame_count - 1);
        assert_eq!(player.state, AnimationPlaybackState::Stopped);
        player.set_speed(f32::INFINITY);
        player.play();
        assert!(!player.advance(elapsed, frame_count, 24.0));
    }
}
