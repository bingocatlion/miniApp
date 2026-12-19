//! Durable recovery checkpoints for Wire2 account and device synchronization.

use super::dialog_snapshot::PROGRESS_KEY;
use super::group_timeline;
use super::storage::{Result, UpdatesStorage, UpdatesWriteBatch};
use super::types::{EnvelopeDialogRecord, EnvelopeSnapshotPhase, LocalUpdatesState};
use crate::errors::SdkError;
use crate::wire2_config::EnvelopeSyncScope;

/// Replaces both QTS positions while retaining the current account coordinates.
pub(super) struct ResetInboxPosition {
    pub scope: EnvelopeSyncScope,
    pub cursor: LocalUpdatesState,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for ResetInboxPosition {
    /// Commits the lowered applied position and the new confirmation baseline together.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()> {
        storage
            .save_envelope_sync_state(&self.scope, &self.cursor)
            .await?;
        storage.clear_envelope_acked_qts(&self.scope).await?;
        storage
            .save_envelope_acked_qts(&self.scope, self.cursor.qts)
            .await
    }
}

/// Records a new cache generation and clears cached rows for that scope.
pub(super) struct InvalidateCache {
    pub scope: EnvelopeSyncScope,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for InvalidateCache {
    /// Atomically removes stale rows and records that PTS and SEQ need a new baseline.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()> {
        let local = storage
            .get_envelope_sync_state(&self.scope)
            .await?
            .ok_or_else(|| SdkError::StorageError("missing Wire2 reset cursor".into()))?;
        let generation = storage
            .get_envelope_dialog_record(&self.scope, PROGRESS_KEY)
            .await?
            .map_or(0, |progress| progress.generation)
            .checked_add(1)
            .ok_or_else(|| SdkError::StorageError("Wire2 cache generation exhausted".into()))?;
        for group_id in storage.envelope_group_history_ids(&self.scope).await? {
            group_timeline::clear_projection(storage, group_id).await?;
        }
        storage.invalidate_envelope_plain_cache(&self.scope).await?;
        storage
            .save_envelope_sync_state(
                &self.scope,
                &LocalUpdatesState {
                    app_id: self.scope.app_id,
                    qts: local.qts,
                    ..Default::default()
                },
            )
            .await?;
        storage
            .save_envelope_dialog_record(
                &self.scope,
                PROGRESS_KEY,
                &EnvelopeDialogRecord {
                    generation,
                    phase: EnvelopeSnapshotPhase::AwaitingBaseline as i32,
                    ..Default::default()
                },
            )
            .await
    }
}

/// Carries an authenticated replacement baseline to its cache generation.
pub(super) struct SaveBaseline {
    pub scope: EnvelopeSyncScope,
    pub generation: u64,
    pub cursor: LocalUpdatesState,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for SaveBaseline {
    /// Advances the reset checkpoint while leaving the history unavailable until a snapshot arrives.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()> {
        let record = storage
            .get_envelope_dialog_record(&self.scope, PROGRESS_KEY)
            .await?
            .filter(|progress| {
                progress.generation == self.generation
                    && progress.phase == EnvelopeSnapshotPhase::AwaitingBaseline as i32
            })
            .ok_or(crate::SdkError::operation_cancelled())?;
        storage
            .save_envelope_sync_state(&self.scope, &self.cursor)
            .await?;
        storage
            .save_envelope_dialog_record(
                &self.scope,
                PROGRESS_KEY,
                &EnvelopeDialogRecord {
                    phase: EnvelopeSnapshotPhase::AwaitingSnapshot as i32,
                    ..record
                },
            )
            .await
    }
}
