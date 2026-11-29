//! Host adapter for the shared in-memory Updates state.

use std::ops::Deref;

pub use mp_im::routing::update_state::{ChannelStateSnapshot, UpdateSlice, UpdateStateSnapshot};

/// Keeps the host's default application resolution at the compatibility entry point.
#[derive(Clone)]
pub struct UpdateStateManager(mp_im::routing::update_state::UpdateStateManager);

impl UpdateStateManager {
    /// Creates state using the configured platform default application.
    pub fn new() -> Self {
        Self(
            mp_im::routing::update_state::UpdateStateManager::with_default_app_id(
                crate::config::get_default_app_id,
            ),
        )
    }
}

impl Default for UpdateStateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for UpdateStateManager {
    type Target = mp_im::routing::update_state::UpdateStateManager;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
