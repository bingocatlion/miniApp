//! Pull-based host delivery of readiness snapshots owned by one bound container.

use std::{collections::VecDeque, sync::Arc};

use serde::Serialize;
use tokio::sync::watch;
use uuid::Uuid;

use crate::{
    lock::Mutex,
    readiness::{ReadinessEvent, ReadinessSubscription, ReadinessVector},
};

use super::Rejection;

/// One packet for the host's `MPUpdate.onEvent` callback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeEvent {
    /// A new snapshot and its monotonically increasing per-watch sequence.
    Event {
        sub: String,
        seq: u64,
        payload: ReadinessEvent,
    },
    /// The account binding or ticket ended.
    End { sub: String },
}

struct Watch {
    sub: String,
    seq: u64,
    last: Option<ReadinessVector>,
}

#[derive(Default)]
struct WatchState {
    attached: Option<Uuid>,
    watches: VecDeque<Watch>,
}

/// All readiness watches owned by exactly one binding generation and ticket.
pub(crate) struct ReadinessWatches {
    state: Mutex<WatchState>,
    changed: watch::Sender<()>,
}

impl Default for ReadinessWatches {
    /// Starts an empty container registry with no attached host.
    fn default() -> Self {
        Self {
            state: Mutex::new(WatchState::default()),
            changed: watch::Sender::new(()),
        }
    }
}

impl ReadinessWatches {
    /// Allocates one logical watch before the host attaches its callback.
    pub(super) fn watch(&self) -> String {
        let sub = format!("w_{}", Uuid::now_v7());
        self.state.lock().watches.push_back(Watch {
            sub: sub.clone(),
            seq: 0,
            last: None,
        });
        self.changed.send_replace(());
        sub
    }

    /// Idempotently removes a watch owned by this container.
    pub(super) fn unwatch(&self, sub: &str) {
        self.state.lock().watches.retain(|watch| watch.sub != sub);
        self.changed.send_replace(());
    }

    /// Attaches a single physical host stream to the container's logical watches.
    pub(super) fn attach(
        self: &Arc<Self>,
        source: ReadinessSubscription,
    ) -> Result<BridgeSubscription, Rejection> {
        let mut state = self.state.lock();
        if state.attached.is_some() {
            return Err(Rejection::SurfaceDisabled("subscription_already_attached"));
        }
        if state.watches.is_empty() {
            return Err(Rejection::SurfaceDisabled("watch_required"));
        }
        let id = Uuid::now_v7();
        state.attached = Some(id);
        Ok(BridgeSubscription {
            id,
            source,
            watches: self.clone(),
            changed: self.changed.subscribe(),
            ended: false,
        })
    }

    /// Gets the next pending watch in round-robin order while coalescing readiness snapshots.
    fn next_snapshot(&self, id: Uuid, current: ReadinessVector) -> Option<BridgeEvent> {
        let mut state = self.state.lock();
        if state.attached != Some(id) {
            return None;
        }
        let position = state
            .watches
            .iter()
            .position(|watch| watch.last.as_ref() != Some(&current))?;
        let mut watch = state.watches.remove(position)?;
        watch.seq += 1;
        watch.last = Some(current.clone());
        let event = BridgeEvent::Event {
            sub: watch.sub.clone(),
            seq: watch.seq,
            payload: ReadinessEvent::Readiness { vector: current },
        };
        state.watches.push_back(watch);
        Some(event)
    }

    /// Releases one logical watch and emits its terminal packet.
    fn next_end(&self, id: Uuid) -> Option<BridgeEvent> {
        let mut state = self.state.lock();
        if state.attached != Some(id) {
            return None;
        }
        let ended = state
            .watches
            .pop_front()
            .map(|watch| BridgeEvent::End { sub: watch.sub });
        if state.watches.is_empty() {
            state.attached = None;
        }
        ended
    }

    /// Clears only the watches owned by the current attachment.
    fn cancel(&self, id: Uuid) {
        let mut state = self.state.lock();
        if state.attached == Some(id) {
            state.attached = None;
            state.watches.clear();
            self.changed.send_replace(());
        }
    }
}

/// The one physical readiness stream for a bound container.
pub struct BridgeSubscription {
    id: Uuid,
    source: ReadinessSubscription,
    watches: Arc<ReadinessWatches>,
    changed: watch::Receiver<()>,
    ended: bool,
}

impl BridgeSubscription {
    /// Waits for a snapshot, an ended watch, or cancellation.
    /// The readiness source keeps one latest snapshot and does not queue obsolete vectors.
    pub async fn next(&mut self) -> Option<BridgeEvent> {
        loop {
            self.changed.borrow_and_update();
            if self.watches.state.lock().attached != Some(self.id) {
                return None;
            }
            if self.ended {
                return self.watches.next_end(self.id);
            }
            match self.source.current() {
                Ok(current) => {
                    if let Some(event) = self.watches.next_snapshot(self.id, current) {
                        return Some(event);
                    }
                }
                Err(_) => {
                    self.ended = true;
                    continue;
                }
            }
            tokio::select! {
                _ = self.changed.changed() => {}
                result = self.source.next() => self.ended = result.is_err(),
            }
        }
    }

    /// Closes this attachment, releases its logical watches and wakes pending delivery.
    pub fn cancel(&self) {
        self.watches.cancel(self.id);
    }

    /// Gives the host a cancellation callback for use while the delivery loop is waiting.
    pub fn cancellation(&self) -> impl Fn() + Send + Sync + 'static {
        let watches = self.watches.clone();
        let id = self.id;
        move || watches.cancel(id)
    }
}

impl Drop for BridgeSubscription {
    /// Prevents a dropped host callback from leaving orphan watches.
    fn drop(&mut self) {
        self.cancel();
    }
}
