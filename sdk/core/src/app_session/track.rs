//! Tracks distribution events under the application's current launch.

use std::sync::Arc;

use crate::{
    mini_updates::events::{EventFlush, LaunchTrackEvent, TRACK_BATCH_MAX},
    MpSdk, SdkError, SdkModule, SdkResult,
};

use super::{inactive_session, AppLifetime, AppSession};

/// An event queue handle scoped to a bound application and its exact launch ticket.
pub struct TrackClient {
    app: AppSession,
}

impl AppSession {
    /// Opens the event queue client for the admitted application.
    pub fn track(&self) -> SdkResult<TrackClient> {
        let client = TrackClient { app: self.clone() };
        client.context()?;
        Ok(client)
    }
}

impl TrackClient {
    /// Records one event durably and returns the pending count.
    pub async fn track(&self, event: LaunchTrackEvent) -> SdkResult<usize> {
        self.track_batch(vec![event]).await
    }

    /// Records a bounded batch using the application and release named by the ticket.
    pub async fn track_batch(&self, events: Vec<LaunchTrackEvent>) -> SdkResult<usize> {
        let (sdk, lifetime) = self.context()?;
        if events.len() > TRACK_BATCH_MAX {
            return Err(invalid_events());
        }
        let app_id = self.app.namespace().app_id();
        let release = sdk
            .tickets
            .launch_info(&self.app.ticket, app_id)?
            .ok_or_else(|| {
                SdkError::api_failure(9012, "launch release unavailable for telemetry".into())
            })?;
        let events = events
            .into_iter()
            .map(|event| {
                event
                    .into_event(app_id, &release)
                    .ok_or_else(invalid_events)
            })
            .collect::<SdkResult<Vec<_>>>()?;
        let queue = sdk.event_queue(app_id)?;
        lifetime.check()?;
        queue.enqueue(events).await
    }

    /// Counts pending events visible to the launch.
    pub async fn pending_count(&self) -> SdkResult<usize> {
        let (sdk, _) = self.context()?;
        sdk.event_queue(self.app.namespace().app_id())?
            .pending_count()
            .await
    }

    /// Sends one signed batch under the launch's lifetime and applies its receipt.
    pub async fn flush(&self) -> SdkResult<EventFlush> {
        let (sdk, lifetime) = self.context()?;
        let os = &sdk.device_sessions()?.metadata().platform;
        let send = sdk.flush_events(self.app.namespace().app_id(), "unknown", os);
        tokio::select! {
            biased;
            () = lifetime.ended() => lifetime.check().and(Err(inactive_session())),
            result = send => result,
        }
    }

    /// Rechecks that the host enabled Updates and that the app and ticket remain active.
    fn context(&self) -> SdkResult<(Arc<MpSdk>, AppLifetime)> {
        let (sdk, _) = self.app.oauth_context(&[])?;
        sdk.modules().require(SdkModule::Updates)?;
        let lifetime = self.app.lifetime(&sdk)?;
        Ok((sdk, lifetime))
    }
}

/// Rejects invalid timestamps and oversized recording batches.
fn invalid_events() -> SdkError {
    SdkError::api_failure(1001, "invalid launch telemetry events".into())
}
