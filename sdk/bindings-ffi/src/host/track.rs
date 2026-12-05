//! Launch-scoped distribution telemetry for native hosts.

use std::sync::Arc;

use mp_sdk_core::{app_session::TrackClient as CoreTrack, mini_updates::events::EventFlush};

use crate::{error::FfiResult, runtime::InstanceRuntime};

use super::AppSession;

pub use mp_sdk_core::mini_updates::events::{LaunchTrackEvent, LaunchTrackEventKind};

/// Outcome of sending a bounded batch from the current application's event queue.
#[derive(Debug, PartialEq, Eq)]
pub enum TrackFlushResult {
    Empty,
    Deferred { not_before_ms: i64 },
    Delivered { accepted: u32, dropped: u32 },
}

impl From<EventFlush> for TrackFlushResult {
    /// Preserves the delivery receipt and any absolute retry deadline.
    fn from(result: EventFlush) -> Self {
        match result {
            EventFlush::Empty => Self::Empty,
            EventFlush::Deferred { not_before } => Self::Deferred {
                not_before_ms: not_before.timestamp_millis(),
            },
            EventFlush::Delivered { accepted, dropped } => Self::Delivered {
                accepted: accepted as u32,
                dropped: dropped as u32,
            },
        }
    }
}

/// Persistent launch and update telemetry for the current application.
pub struct TrackClient {
    core: Arc<CoreTrack>,
    runtime: InstanceRuntime,
}

impl AppSession {
    /// Opens the distribution event queue for the current launch.
    pub fn track(&self) -> FfiResult<Arc<TrackClient>> {
        Ok(Arc::new(TrackClient {
            core: Arc::new(self.core.track()?),
            runtime: self.runtime.clone(),
        }))
    }
}

impl TrackClient {
    /// Records one event and returns the pending count.
    pub async fn track(&self, event: LaunchTrackEvent) -> FfiResult<u32> {
        self.track_batch(vec![event]).await
    }

    /// Records a batch durably and returns the pending count after FIFO eviction.
    pub async fn track_batch(&self, events: Vec<LaunchTrackEvent>) -> FfiResult<u32> {
        let core = self.core.clone();
        let pending = self
            .runtime
            .run(async move { core.track_batch(events).await })
            .await??;
        Ok(pending as u32)
    }

    /// Counts the events awaiting a complete distribution receipt.
    pub async fn pending_count(&self) -> FfiResult<u32> {
        Ok(self.core.pending_count().await? as u32)
    }

    /// Submits one signed batch and returns its result.
    pub async fn flush(&self) -> FfiResult<TrackFlushResult> {
        let core = self.core.clone();
        let result = self
            .runtime
            .run_local(move || async move { core.flush().await })
            .await??;
        Ok(result.into())
    }
}
