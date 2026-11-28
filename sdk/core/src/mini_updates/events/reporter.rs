//! Runs the event queue using the host's foreground lifecycle.

use std::{future::pending, sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use tokio::sync::{watch, Notify};
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use super::{AppEventQueue, DistEvent, EventFlush};
use crate::{MpSdk, SdkResult};

const ACTIVE_INTERVAL: Duration = Duration::from_secs(30);
const ACTIVE_THRESHOLD: usize = 100;

/// Tracks events and runs foreground delivery for one application.
pub struct EventReporter {
    sdk: Arc<MpSdk>,
    queue: AppEventQueue,
    app_id: String,
    dimina: String,
    os: String,
    wake: Notify,
}

impl MpSdk {
    /// Prepares a reporter using this SDK's configured device and application queue.
    pub fn event_reporter(
        self: &Arc<Self>,
        app_id: &str,
        dimina: &str,
        os: &str,
    ) -> SdkResult<EventReporter> {
        Ok(EventReporter {
            sdk: self.clone(),
            queue: self.event_queue(app_id)?,
            app_id: app_id.into(),
            dimina: dimina.into(),
            os: os.into(),
            wake: Notify::new(),
        })
    }
}

impl EventReporter {
    /// Records events durably and wakes the foreground reporter at the threshold.
    pub async fn enqueue(&self, events: Vec<DistEvent>) -> SdkResult<usize> {
        let count = self.queue.enqueue(events).await?;
        if count >= ACTIVE_THRESHOLD {
            self.wake.notify_one();
        }
        Ok(count)
    }

    /// Flushes on the host's foreground interval, threshold, and transition to background.
    pub async fn run(&self, mut foreground: watch::Receiver<bool>) -> SdkResult<()> {
        let mut active = *foreground.borrow_and_update();
        let mut tick_at = Instant::now() + ACTIVE_INTERVAL;
        let mut flush = active && self.queue.pending_count().await? >= ACTIVE_THRESHOLD;
        let mut retry_at = None;
        loop {
            if flush {
                retry_at = match self.drain().await {
                    Ok(deadline) => deadline,
                    Err(error) => {
                        tracing::debug!(code = error.error_code(), "event reporter will retry");
                        Some(crate::time::utc_now() + chrono::Duration::seconds(30))
                    }
                };
                tick_at = Instant::now() + ACTIVE_INTERVAL;
            }
            let now = crate::time::utc_now();
            let waiting = retry_at.is_some_and(|deadline| deadline > now);
            let sleep = async {
                if !active {
                    return pending::<()>().await;
                }
                let delay = retry_at.map_or_else(
                    || tick_at.saturating_duration_since(Instant::now()),
                    |deadline| {
                        (deadline - now)
                            .to_std()
                            .unwrap_or_default()
                            .min(ACTIVE_INTERVAL)
                    },
                );
                crate::time::sleep(delay).await;
            };
            tokio::select! {
                biased;
                changed = foreground.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    let next = *foreground.borrow_and_update();
                    if !active && next {
                        tick_at = Instant::now() + ACTIVE_INTERVAL;
                    }
                    flush = !waiting && ((active && !next)
                        || (!active && next && self.queue.pending_count().await? >= ACTIVE_THRESHOLD));
                    active = next;
                }
                () = self.wake.notified(), if active && !waiting => flush = true,
                () = sleep => flush = retry_at.is_none_or(|deadline| deadline <= crate::time::utc_now()),
            }
        }
    }

    /// Drains a bounded backlog while honoring the queue's persisted delivery fence.
    async fn drain(&self) -> SdkResult<Option<DateTime<Utc>>> {
        let mut remaining = self.queue.pending_count().await?;
        while remaining > 0 {
            match self
                .sdk
                .flush_events(&self.app_id, &self.dimina, &self.os)
                .await?
            {
                EventFlush::Empty => break,
                EventFlush::Deferred { not_before } => return Ok(Some(not_before)),
                EventFlush::Delivered { accepted, dropped } => {
                    remaining = remaining.saturating_sub(accepted + dropped);
                }
            }
        }
        Ok(None)
    }
}
