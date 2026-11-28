//! Bounded delivery of readiness events owned by one bound container.

use std::{collections::VecDeque, sync::Arc};

use serde::Serialize;
use tokio::sync::watch;
use uuid::Uuid;

use crate::{
    lock::Mutex,
    readiness::{AccountState, ReadinessEvent, ReadinessSubscription, ReadinessVector},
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
    /// An existing watch must recover after falling behind the host event source.
    Error {
        sub: String,
        code: i32,
        error_key: &'static str,
        #[serde(rename = "errMsg")]
        err_msg: &'static str,
    },
    /// The account binding or ticket ended.
    End { sub: String },
}

struct Watch {
    sub: String,
    seq: u64,
    queue: ReadinessQueue,
}

const MAX_PENDING_EVENTS: usize = 256;

#[derive(Default)]
struct ReadinessQueue {
    snapshots: VecDeque<ReadinessVector>,
    overflow: Overflow,
}

#[derive(Default)]
enum Overflow {
    #[default]
    Clear,
    Pending,
    Reported,
}

impl ReadinessQueue {
    /// Coalesce progress in the last state while preserving ordered account transitions.
    fn push(&mut self, vector: ReadinessVector) {
        if !matches!(self.overflow, Overflow::Clear) {
            return;
        }
        if let Some(last) = self
            .snapshots
            .back_mut()
            .filter(|last| last.account == vector.account)
        {
            *last = vector;
        } else if self.snapshots.len() == MAX_PENDING_EVENTS {
            self.snapshots = VecDeque::new();
            self.overflow = Overflow::Pending;
            tracing::debug!(
                limit = MAX_PENDING_EVENTS,
                "bridge watch event queue overflow"
            );
        } else {
            self.snapshots.push_back(vector);
        }
    }

    /// Dequeue the next packet, reporting a single recovery signal for an overflowed watch.
    fn pop(&mut self, sub: &str, seq: &mut u64) -> Option<BridgeEvent> {
        if matches!(self.overflow, Overflow::Pending) {
            self.overflow = Overflow::Reported;
            return Some(BridgeEvent::Error {
                sub: sub.to_owned(),
                code: 9015,
                error_key: "sdk.event_overflow",
                err_msg: "MPUpdate.onEvent:fail event queue overflow",
            });
        }
        let vector = self.snapshots.pop_front()?;
        *seq += 1;
        Some(BridgeEvent::Event {
            sub: sub.to_owned(),
            seq: *seq,
            payload: ReadinessEvent::Readiness { vector },
        })
    }
}

struct Attachment {
    id: Uuid,
    ended: bool,
}

#[derive(Default)]
struct WatchState {
    attached: Option<Attachment>,
    watches: VecDeque<Watch>,
    latest: Option<ReadinessVector>,
    account: Option<AccountState>,
}

impl WatchState {
    /// Update each watch from the same container snapshot while holding its registry lock.
    fn publish(&mut self, mut vector: ReadinessVector) -> bool {
        if let Some(account) = self.account {
            vector.account = account;
        }
        if self.latest.as_ref() == Some(&vector) {
            return false;
        }
        for watch in &mut self.watches {
            watch.queue.push(vector.clone());
        }
        self.latest = Some(vector);
        true
    }
}

enum Poll {
    Packet(BridgeEvent),
    Pending,
    Closed,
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
    pub(super) fn watch(&self, initial: ReadinessVector) -> String {
        let sub = format!("w_{}", Uuid::now_v7());
        let mut state = self.state.lock();
        state.publish(initial);
        let mut queue = ReadinessQueue::default();
        if let Some(latest) = &state.latest {
            queue.push(latest.clone());
        }
        state.watches.push_back(Watch {
            sub: sub.clone(),
            seq: 0,
            queue,
        });
        drop(state);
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
        initial: ReadinessVector,
    ) -> Result<BridgeSubscription, Rejection> {
        let mut state = self.state.lock();
        if state.attached.is_some() {
            return Err(Rejection::SurfaceDisabled("subscription_already_attached"));
        }
        if state.watches.is_empty() {
            return Err(Rejection::SurfaceDisabled("watch_required"));
        }
        let id = Uuid::now_v7();
        state.attached = Some(Attachment { id, ended: false });
        state.publish(initial);
        Ok(BridgeSubscription {
            id,
            source,
            watches: self.clone(),
            changed: self.changed.subscribe(),
        })
    }

    /// Records account transitions synchronously so progress sampling cannot overwrite them.
    pub(crate) fn publish_account(&self, account: AccountState) {
        let mut state = self.state.lock();
        if state.account == Some(account) {
            return;
        }
        state.account = Some(account);
        if let Some(latest) = state.latest.clone() {
            if state.publish(latest) {
                self.changed.send_replace(());
            }
        }
    }

    /// Applies the latest sampled progress to the active attachment.
    fn publish_progress(&self, id: Uuid, vector: ReadinessVector) {
        let mut state = self.state.lock();
        if state
            .attached
            .as_ref()
            .is_some_and(|active| active.id == id && !active.ended)
        {
            state.publish(vector);
        }
    }

    /// Fences pending packets before the stream sends terminal packets.
    fn finish(&self, id: Uuid) {
        let mut state = self.state.lock();
        if let Some(active) = state
            .attached
            .as_mut()
            .filter(|active| active.id == id && !active.ended)
        {
            active.ended = true;
            state.latest = None;
        }
    }

    /// Pull one packet in round-robin order, releasing watches after their authority ends.
    fn poll(&self, id: Uuid) -> Poll {
        let mut state = self.state.lock();
        let Some(active) = state.attached.as_ref().filter(|active| active.id == id) else {
            return Poll::Closed;
        };
        if active.ended {
            if let Some(watch) = state.watches.pop_front() {
                return Poll::Packet(BridgeEvent::End { sub: watch.sub });
            }
            state.attached = None;
            return Poll::Closed;
        }
        for _ in 0..state.watches.len() {
            let Some(mut watch) = state.watches.pop_front() else {
                break;
            };
            let packet = watch.queue.pop(&watch.sub, &mut watch.seq);
            state.watches.push_back(watch);
            if let Some(packet) = packet {
                return Poll::Packet(packet);
            }
        }
        Poll::Pending
    }

    /// Clears only the watches owned by the current attachment.
    fn cancel(&self, id: Uuid) {
        let mut state = self.state.lock();
        if state
            .attached
            .as_ref()
            .is_some_and(|active| active.id == id)
        {
            state.attached = None;
            state.watches.clear();
            state.latest = None;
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
}

impl BridgeSubscription {
    /// Waits for a snapshot, an ended watch, or cancellation.
    /// Pending payloads are fenced as soon as the originating ticket or binding ends.
    pub async fn next(&mut self) -> Option<BridgeEvent> {
        loop {
            self.changed.borrow_and_update();
            match self.source.current() {
                Ok(current) => self.watches.publish_progress(self.id, current),
                Err(_) => self.watches.finish(self.id),
            }
            match self.watches.poll(self.id) {
                Poll::Packet(event) => return Some(event),
                Poll::Closed => return None,
                Poll::Pending => {}
            }
            tokio::select! {
                _ = self.changed.changed() => {},
                result = self.source.next() => {
                    if result.is_err() {
                        self.watches.finish(self.id);
                    }
                },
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readiness::{AccountState, ConnectionState};
    use serde_json::{json, Value};

    /// A full queue retains ordered account transitions and one latest progress entry per state.
    #[test]
    fn should_coalesce_progress_and_report_an_overflow_only_once() {
        let mut queue = ReadinessQueue::default();
        let snapshot = |index: usize, connection| ReadinessVector {
            account: if index % 2 == 0 {
                AccountState::Binding
            } else {
                AccountState::Authenticated
            },
            connection,
            ..ReadinessVector::default()
        };
        for index in 0..MAX_PENDING_EVENTS {
            queue.push(snapshot(index, ConnectionState::Connecting));
            queue.push(snapshot(index, ConnectionState::Online));
        }
        let mut seq = 0;
        assert_eq!(
            queue.pop("w_fixture", &mut seq),
            Some(BridgeEvent::Event {
                sub: "w_fixture".into(),
                seq: 1,
                payload: ReadinessEvent::Readiness {
                    vector: snapshot(0, ConnectionState::Online)
                },
            })
        );
        queue.push(snapshot(MAX_PENDING_EVENTS, ConnectionState::Offline));
        queue.push(snapshot(MAX_PENDING_EVENTS + 1, ConnectionState::Offline));
        let catalog: Value =
            serde_json::from_str(include_str!("../../../tests/bridge-fixtures/catalog.json"))
                .unwrap();
        let mut expected = catalog["failures"]
            .as_array()
            .unwrap()
            .iter()
            .find(|sample| sample["name"] == "event_overflow")
            .unwrap()["result"]
            .clone();
        expected["errMsg"] = json!("MPUpdate.onEvent:fail event queue overflow");
        assert_eq!(
            serde_json::to_value(queue.pop("w_fixture", &mut seq)).unwrap(),
            expected
        );
        queue.push(snapshot(0, ConnectionState::Connecting));
        assert_eq!(queue.pop("w_fixture", &mut seq), None);
        assert_eq!(seq, 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    proptest::proptest! {
        /// Arbitrary registrations and attempted removals conserve exactly the live watches.
        #[test]
        fn should_conserve_watches_in_any_registration_and_removal_order(
            operations in proptest::collection::vec((proptest::bool::ANY, proptest::num::usize::ANY), 0..192),
        ) {
            use std::collections::HashSet;

            let registry = ReadinessWatches::default();
            let mut issued = Vec::new();
            let mut live = HashSet::new();
            for (create, index) in operations {
                if create {
                    let sub = registry.watch(ReadinessVector::default());
                    proptest::prop_assert!(live.insert(sub.clone()));
                    issued.push(sub);
                } else {
                    let sub = if issued.is_empty() || index % 5 == 0 {
                        "w_unknown"
                    } else {
                        issued[index % issued.len()].as_str()
                    };
                    registry.unwatch(sub);
                    live.remove(sub);
                }
                let state = registry.state.lock();
                proptest::prop_assert_eq!(state.watches.len(), live.len());
                proptest::prop_assert!(state.watches.iter().all(|watch| live.contains(&watch.sub)));
            }
        }
    }
}
