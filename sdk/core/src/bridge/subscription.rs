//! Bounded delivery of module events owned by one bound container.

use std::{collections::VecDeque, sync::Arc};

use serde::Serialize;
use tokio::sync::watch;
use uuid::Uuid;

#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
use crate::app_session::{video::VideoTask, AppVideoTask};
#[cfg(feature = "im")]
use crate::readiness::ConnectionState;
use crate::{
    app_session::AppLifetime,
    lock::Mutex,
    readiness::{AccountState, ReadinessEvent, ReadinessSubscription, ReadinessVector},
};

#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
use super::media::MediaTaskEvent;
use super::{
    auth::{AuthBridgeEvent, AuthSnapshot, AuthSource},
    Rejection,
};

/// One packet for a host module's `onEvent` callback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeEvent {
    /// A new snapshot and its monotonically increasing per-watch sequence.
    Event {
        sub: String,
        seq: u64,
        payload: ReadinessEvent,
    },
    /// Authorization state and grant changes on this launch ticket.
    #[serde(rename = "event")]
    Auth {
        sub: String,
        seq: u64,
        payload: AuthBridgeEvent,
    },
    /// Progress or a final result belonging to a watched media task.
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    #[serde(rename = "event")]
    MediaTask {
        sub: String,
        seq: u64,
        payload: MediaTaskEvent,
    },
    /// The connection state of this container's authenticated IM channel.
    #[cfg(feature = "im")]
    #[serde(rename = "event")]
    ImConnection {
        sub: String,
        seq: u64,
        payload: ImConnectionEvent,
    },
    /// A delivery or service failure on an existing watch.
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

/// IM connection state emitted through `MPIM.onEvent`.
#[cfg(feature = "im")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImConnectionEvent {
    /// A snapshot of the connection axis for this launch ticket.
    Connection { state: ConnectionState },
}

#[derive(Clone, Copy)]
pub(crate) enum BridgeStream {
    Auth,
    File,
    Media,
    P2p,
    Update,
    #[cfg(feature = "im")]
    Im,
}

impl BridgeStream {
    /// Returns the overflow message for the callback's registered module.
    fn overflow_message(self) -> &'static str {
        match self {
            Self::Auth => "MPAuth.onEvent:fail event queue overflow",
            Self::File => "MPFile.onEvent:fail event queue overflow",
            Self::Media => "MPMedia.onEvent:fail event queue overflow",
            Self::P2p => "MPP2P.onEvent:fail event queue overflow",
            Self::Update => "MPUpdate.onEvent:fail event queue overflow",
            #[cfg(feature = "im")]
            Self::Im => "MPIM.onEvent:fail event queue overflow",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum PendingEvent {
    Auth(AuthSnapshot),
    AuthRevoked(u64),
    Readiness(ReadinessVector),
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    MediaTask(AppVideoTask),
    #[cfg(feature = "im")]
    Connection(ConnectionState),
    #[cfg(feature = "im")]
    ImSessionDenied,
}

impl PendingEvent {
    /// Drops authorization data from a binding generation that no longer owns the ticket.
    fn stale_auth(&self, current: Option<u64>) -> bool {
        match self {
            Self::Auth(snapshot) => snapshot.epoch.is_some() && snapshot.epoch != current,
            Self::AuthRevoked(epoch) => Some(*epoch) != current,
            _ => false,
        }
    }

    /// Combines progress within an account phase and keeps connection changes and errors ordered.
    fn replaces(&self, older: &Self) -> bool {
        matches!((self, older), (Self::Readiness(new), Self::Readiness(old)) if new.account == old.account)
    }

    /// Encodes the packet for one logical watch without reusing its sequence across modules.
    fn deliver(self, sub: String, seq: &mut u64) -> BridgeEvent {
        match self {
            Self::Auth(snapshot) => {
                *seq += 1;
                BridgeEvent::Auth {
                    sub,
                    seq: *seq,
                    payload: snapshot.into_event(),
                }
            }
            Self::AuthRevoked(_) => {
                *seq += 1;
                BridgeEvent::Auth {
                    sub,
                    seq: *seq,
                    payload: AuthBridgeEvent::AuthorizationRevoked,
                }
            }
            Self::Readiness(vector) => {
                *seq += 1;
                BridgeEvent::Event {
                    sub,
                    seq: *seq,
                    payload: ReadinessEvent::Readiness { vector },
                }
            }
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Self::MediaTask(task) => {
                *seq += 1;
                BridgeEvent::MediaTask {
                    sub,
                    seq: *seq,
                    payload: MediaTaskEvent::new(task),
                }
            }
            #[cfg(feature = "im")]
            Self::Connection(state) => {
                *seq += 1;
                BridgeEvent::ImConnection {
                    sub,
                    seq: *seq,
                    payload: ImConnectionEvent::Connection { state },
                }
            }
            #[cfg(feature = "im")]
            Self::ImSessionDenied => BridgeEvent::Error {
                sub,
                code: 3801,
                error_key: "error.im.session",
                err_msg: "MPIM.onEvent:fail IM session not allowed",
            },
        }
    }
}

struct Watch {
    sub: String,
    seq: u64,
    queue: EventQueue,
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    media_task: Option<MediaTaskWatch>,
}

#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
struct MediaTaskWatch {
    task: Arc<VideoTask>,
    latest: Option<AppVideoTask>,
}

#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
impl MediaTaskWatch {
    /// Samples this watch's task even when it completed before the host attached.
    fn sample(&mut self) -> Option<PendingEvent> {
        let snapshot = self.task.current().ok()?;
        if self.latest.as_ref() == Some(&snapshot) {
            return None;
        }
        self.latest = Some(snapshot.clone());
        Some(PendingEvent::MediaTask(snapshot))
    }
}

const MAX_PENDING_EVENTS: usize = 256;

#[derive(Default)]
struct EventQueue {
    pending: VecDeque<PendingEvent>,
    overflow: Overflow,
}

#[derive(Default)]
enum Overflow {
    #[default]
    Clear,
    Pending,
    Reported,
}

impl EventQueue {
    /// Coalesce progress in the last state while preserving ordered account transitions.
    fn push(&mut self, event: PendingEvent) {
        if !matches!(self.overflow, Overflow::Clear) {
            return;
        }
        if let Some(last) = self.pending.back_mut().filter(|last| event.replaces(last)) {
            *last = event;
        } else if self.pending.len() == MAX_PENDING_EVENTS {
            self.pending = VecDeque::new();
            self.overflow = Overflow::Pending;
            tracing::debug!(
                limit = MAX_PENDING_EVENTS,
                "bridge watch event queue overflow"
            );
        } else {
            self.pending.push_back(event);
        }
    }

    /// Dequeue the next packet, reporting a single recovery signal for an overflowed watch.
    fn pop(&mut self, stream: BridgeStream, sub: &str, seq: &mut u64) -> Option<BridgeEvent> {
        if matches!(self.overflow, Overflow::Pending) {
            self.overflow = Overflow::Reported;
            return Some(BridgeEvent::Error {
                sub: sub.to_owned(),
                code: 9015,
                error_key: "sdk.event_overflow",
                err_msg: stream.overflow_message(),
            });
        }
        self.pending
            .pop_front()
            .map(|event| event.deliver(sub.to_owned(), seq))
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
    latest: Option<PendingEvent>,
    account: Option<AccountState>,
}

impl WatchState {
    /// Publish the module's snapshot without changing the current account phase.
    fn sample(&mut self, stream: BridgeStream, snapshot: BridgeSnapshot) -> bool {
        let event = match (stream, snapshot) {
            (BridgeStream::Auth, BridgeSnapshot::Auth(snapshot)) => {
                for watch in &mut self.watches {
                    watch
                        .queue
                        .pending
                        .retain(|event| !event.stale_auth(snapshot.epoch));
                }
                PendingEvent::Auth(snapshot)
            }
            (BridgeStream::Update, BridgeSnapshot::Readiness(mut vector)) => {
                if let Some(account) = self.account {
                    vector.account = account;
                }
                PendingEvent::Readiness(vector)
            }
            #[cfg(feature = "im")]
            (BridgeStream::Im, BridgeSnapshot::Readiness(vector)) => {
                PendingEvent::Connection(vector.connection)
            }
            _ => return false,
        };
        if self.latest.as_ref() == Some(&event) {
            return false;
        }
        self.enqueue(&event);
        self.latest = Some(event);
        true
    }

    /// Adds an event only to the logical watches registered when it occurred.
    fn enqueue(&mut self, event: &PendingEvent) {
        for watch in &mut self.watches {
            watch.queue.push(event.clone());
        }
    }
}

enum Poll {
    Packet(BridgeEvent),
    Pending,
    Closed,
}

/// All watches for one module, binding generation and ticket.
pub(crate) struct BridgeWatches {
    stream: BridgeStream,
    state: Mutex<WatchState>,
    changed: watch::Sender<()>,
}

impl BridgeWatches {
    /// Starts an empty container registry with no attached host.
    pub(crate) fn new(stream: BridgeStream) -> Self {
        Self {
            stream,
            state: Mutex::new(WatchState::default()),
            changed: watch::Sender::new(()),
        }
    }
    /// Allocates one logical watch before the host attaches its callback.
    pub(super) fn watch(&self, initial: BridgeSnapshot) -> String {
        let sub = format!("w_{}", Uuid::now_v7());
        let mut state = self.state.lock();
        #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
        let media_task = match &initial {
            BridgeSnapshot::MediaTask(task) => Some(MediaTaskWatch {
                task: task.clone(),
                latest: None,
            }),
            _ => None,
        };
        state.sample(self.stream, initial);
        let mut queue = EventQueue::default();
        if let Some(latest) = &state.latest {
            queue.push(latest.clone());
        }
        state.watches.push_back(Watch {
            sub: sub.clone(),
            seq: 0,
            queue,
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            media_task,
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
        source: BridgeSource,
        initial: BridgeSnapshot,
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
        state.sample(self.stream, initial);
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
        if let Some(PendingEvent::Readiness(latest)) = state.latest.clone() {
            if state.sample(self.stream, BridgeSnapshot::Readiness(latest)) {
                self.changed.send_replace(());
            }
        }
    }

    /// Queues a revocation only for the OAuth operation's bound generation.
    pub(crate) fn publish_auth_revocation(&self, epoch: u64) {
        self.state.lock().enqueue(&PendingEvent::AuthRevoked(epoch));
        self.changed.send_replace(());
    }

    /// Reports a platform IM permission denial on existing connection watches.
    #[cfg(feature = "im")]
    pub(crate) fn publish_im_denied(&self) {
        let mut state = self.state.lock();
        state.enqueue(&PendingEvent::ImSessionDenied);
        self.changed.send_replace(());
    }

    /// Applies the latest sampled progress to the active attachment.
    fn publish_progress(&self, id: Uuid, snapshot: BridgeSnapshot) {
        let mut state = self.state.lock();
        if state
            .attached
            .as_ref()
            .is_some_and(|active| active.id == id && !active.ended)
        {
            state.sample(self.stream, snapshot);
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
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            if let Some(event) = watch.media_task.as_mut().and_then(MediaTaskWatch::sample) {
                watch.queue.push(event);
            }
            let packet = watch.queue.pop(self.stream, &watch.sub, &mut watch.seq);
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

/// The one physical stream for a module of a bound container.
pub struct BridgeSubscription {
    id: Uuid,
    source: BridgeSource,
    watches: Arc<BridgeWatches>,
    changed: watch::Receiver<()>,
}

pub(super) enum BridgeSnapshot {
    Readiness(ReadinessVector),
    Auth(AuthSnapshot),
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    MediaTask(Arc<VideoTask>),
    Waiting,
}

pub(super) enum BridgeSource {
    Readiness(Box<ReadinessSubscription>),
    Auth(AuthSource),
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    Media {
        lifetime: AppLifetime,
        changes: watch::Receiver<()>,
    },
    Lifetime(AppLifetime),
}

impl BridgeSource {
    /// Reads the source while checking that its launch authority is still live.
    pub(super) fn current(&mut self) -> crate::SdkResult<BridgeSnapshot> {
        match self {
            Self::Readiness(source) => source.current().map(BridgeSnapshot::Readiness),
            Self::Auth(source) => source.current().map(BridgeSnapshot::Auth),
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Self::Media { lifetime, .. } => lifetime.check().map(|()| BridgeSnapshot::Waiting),
            Self::Lifetime(lifetime) => lifetime.check().map(|()| BridgeSnapshot::Waiting),
        }
    }

    /// Waits for a changed snapshot or the end of the source's authorized lifetime.
    async fn changed(&mut self) -> crate::SdkResult<()> {
        match self {
            Self::Readiness(source) => source.next().await.map(|_| ()),
            Self::Auth(source) => source.changed().await,
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Self::Media { lifetime, changes } => {
                tokio::select! {
                    () = lifetime.ended() => {},
                    _ = changes.changed() => {},
                }
                lifetime.check()
            }
            Self::Lifetime(lifetime) => {
                lifetime.ended().await;
                lifetime.check()
            }
        }
    }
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
                result = self.source.changed() => {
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

    /// Queued scopes and revocations for a previous account are discarded at delivery.
    #[test]
    fn should_discard_auth_events_after_account_generation_switch() {
        let snapshot = |epoch, scope: &str| {
            BridgeSnapshot::Auth(AuthSnapshot {
                epoch: Some(epoch),
                scopes: vec![scope.into()],
                account_state: AccountState::Authenticated,
            })
        };
        let watches = BridgeWatches::new(BridgeStream::Auth);
        let sub = watches.watch(snapshot(1, "profile"));
        watches.publish_auth_revocation(1);
        let mut registry = watches.state.lock();
        registry.sample(BridgeStream::Auth, snapshot(2, "openid"));
        let watch = registry.watches.front_mut().unwrap();
        assert_eq!(
            watch.queue.pop(BridgeStream::Auth, &sub, &mut watch.seq),
            Some(BridgeEvent::Auth {
                sub: sub.clone(),
                seq: 1,
                payload: AuthBridgeEvent::AuthChanged {
                    account_state: AccountState::Authenticated,
                    scopes: vec!["openid".into()]
                }
            })
        );
        assert_eq!(
            watch.queue.pop(BridgeStream::Auth, &sub, &mut watch.seq),
            None
        );
    }

    /// A full queue retains ordered account transitions and one latest progress entry per state.
    #[test]
    fn should_coalesce_progress_and_report_an_overflow_only_once() {
        let mut queue = EventQueue::default();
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
            queue.push(PendingEvent::Readiness(snapshot(
                index,
                ConnectionState::Connecting,
            )));
            queue.push(PendingEvent::Readiness(snapshot(
                index,
                ConnectionState::Online,
            )));
        }
        let mut seq = 0;
        assert_eq!(
            queue.pop(BridgeStream::Update, "w_fixture", &mut seq),
            Some(BridgeEvent::Event {
                sub: "w_fixture".into(),
                seq: 1,
                payload: ReadinessEvent::Readiness {
                    vector: snapshot(0, ConnectionState::Online)
                },
            })
        );
        queue.push(PendingEvent::Readiness(snapshot(
            MAX_PENDING_EVENTS,
            ConnectionState::Offline,
        )));
        queue.push(PendingEvent::Readiness(snapshot(
            MAX_PENDING_EVENTS + 1,
            ConnectionState::Offline,
        )));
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
            serde_json::to_value(queue.pop(BridgeStream::Update, "w_fixture", &mut seq)).unwrap(),
            expected
        );
        queue.push(PendingEvent::Readiness(snapshot(
            0,
            ConnectionState::Connecting,
        )));
        assert_eq!(queue.pop(BridgeStream::Update, "w_fixture", &mut seq), None);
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

            let registry = BridgeWatches::new(BridgeStream::Update);
            let mut issued = Vec::new();
            let mut live = HashSet::new();
            for (create, index) in operations {
                if create {
                    let sub = registry.watch(BridgeSnapshot::Readiness(ReadinessVector::default()));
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
