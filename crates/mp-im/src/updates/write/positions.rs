//! Positions for compatibility account and channel updates.

use crate::routing::update_state::{ChannelStateSnapshot, UpdateStateManager, UpdateStateSnapshot};
use crate::updates::{
    backends::storage::UpdatesTraitBundle,
    types::{UpdatePartitionKey, UpdatesStorageError},
};

/// Allocates positions in the selected storage for an already resolved application.
pub struct UpdatePositionAllocator<'a> {
    legacy: &'a UpdateStateManager,
    backend: Option<&'a UpdatesTraitBundle>,
}

impl<'a> UpdatePositionAllocator<'a> {
    /// Borrows the same state and backend as the caller's Updates reader and writers.
    pub fn new(legacy: &'a UpdateStateManager, backend: Option<&'a UpdatesTraitBundle>) -> Self {
        Self { legacy, backend }
    }

    /// Advances an account's PTS by its coverage and allocates one account SEQ.
    pub fn next_account(
        &self,
        app_id: i64,
        user_id: i64,
        count: i32,
    ) -> Result<UpdateStateSnapshot, UpdatesStorageError> {
        let state = if let Some(backend) = self.backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            let pts = if count == 1 {
                backend.pts_counter.next_pts(key)?
            } else {
                backend.pts_counter.advance_pts(key, count)?
            };
            let seq = backend.account_seq_counter.next_account_seq(key)?;
            UpdateStateSnapshot {
                pts,
                qts: 0,
                seq,
                date: current_timestamp_seconds(),
            }
        } else {
            self.legacy
                .next_state_for_app_user_with_pts_count(app_id, user_id, count)
        };
        tracing::debug!(target: "updates.manager", app_id, user_id, pts = state.pts, seq = state.seq, "user state allocated");
        Ok(state)
    }

    /// Advances one channel's PTS in the supplied application.
    pub fn next_channel(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> Result<ChannelStateSnapshot, UpdatesStorageError> {
        let state = if let Some(backend) = self.backend {
            let key = UpdatePartitionKey::Channel { app_id, channel_id };
            let pts = backend.pts_counter.next_pts(key)?;
            ChannelStateSnapshot {
                pts,
                date: current_timestamp_seconds(),
            }
        } else {
            self.legacy.next_channel_state_for_app(app_id, channel_id)
        };
        tracing::debug!(target: "updates.manager", app_id, channel_id, pts = state.pts, "channel state allocated");
        Ok(state)
    }
}

/// Provides the wall clock used by storage-backed compatibility snapshots.
fn current_timestamp_seconds() -> i64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::{
        backends::storage::UpdatesStorage,
        config::{UpdatesConfig, UpdatesStorageBackend},
    };

    /// The same numeric ID in another app or partition kind has its own counter.
    #[test]
    fn should_allocate_scoped_account_and_channel_positions_in_both_storage_paths() {
        let legacy = UpdateStateManager::new();
        let backend = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..Default::default()
        })
        .build_trait_bundle()
        .unwrap();

        for store in [None, Some(&backend)] {
            let allocator = UpdatePositionAllocator::new(&legacy, store);
            let batch = allocator.next_account(9, 42, 3).unwrap();
            assert_eq!((batch.pts, batch.seq, batch.qts), (3, 1, 0));
            assert!(batch.date > 0);
            let next = allocator.next_account(9, 42, 1).unwrap();
            assert_eq!((next.pts, next.seq), (4, 2));
            let other_app = allocator.next_account(10, 42, 1).unwrap();
            assert_eq!((other_app.pts, other_app.seq), (1, 1));

            let channel = allocator.next_channel(9, 42).unwrap();
            assert_eq!(channel.pts, 1);
            assert!(channel.date > 0);
            assert_eq!(allocator.next_channel(9, 42).unwrap().pts, 2);
            assert_eq!(allocator.next_channel(10, 42).unwrap().pts, 1);
        }
    }
}
