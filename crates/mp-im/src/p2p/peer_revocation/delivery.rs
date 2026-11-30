//! Shared polling and replay of committed peer revocations.

use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use im_protocol::server::{MessageServer, ServerStorage};
use tokio::{
    sync::broadcast,
    time::{Instant, MissedTickBehavior},
};

use super::{P2pPeerRevocationEvent, DELIVERY_BATCH_LIMIT};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const REPLAY_INTERVAL: Duration = Duration::from_secs(10);
// Keep deduplication entries past the SQL retention window.
const DEDUP_WINDOW: Duration = Duration::from_secs(360);

struct RevocationCursor {
    after: i64,
    delivered: HashMap<i64, Instant>,
    replay_at: Instant,
}

impl RevocationCursor {
    /// Starts reading from the oldest retained event for this host.
    fn new(now: Instant) -> Self {
        Self {
            after: 0,
            delivered: HashMap::new(),
            replay_at: now + REPLAY_INTERVAL,
        }
    }

    /// Advances the scan and returns whether this node has yet to deliver the event.
    fn record(&mut self, id: i64, now: Instant) -> bool {
        self.after = id;
        if let std::collections::hash_map::Entry::Vacant(entry) = self.delivered.entry(id) {
            entry.insert(now);
            return true;
        }
        false
    }

    /// Rechecks the retained window after completing a scan: IDs can commit out of order.
    fn finish_pass(&mut self, now: Instant) {
        if now >= self.replay_at {
            self.replay_at = now + REPLAY_INTERVAL;
            self.after = 0;
            self.delivered
                .retain(|_, sent| now.duration_since(*sent) < DEDUP_WINDOW);
        }
    }
}

/// Delivers a peer revocation using connection-level app isolation.
pub async fn deliver_peer_revocation<S: ServerStorage>(
    server: &MessageServer<S>,
    recipients: Vec<i64>,
    event: &P2pPeerRevocationEvent,
) -> usize {
    let mut delivered = 0;
    for user in recipients {
        match server
            .broadcast_update_to_user_for_app(user, event.app_id, event.update_for(user))
            .await
        {
            Ok(count) => delivered += count,
            Err(_) => tracing::debug!(
                app_id = event.app_id,
                "peer revocation recipient could not be reached"
            ),
        }
    }
    delivered
}

/// Provides the authorized recipient scope and transport for one gateway.
#[async_trait::async_trait]
pub trait PeerRevocationHost: Send + Sync {
    /// The host's eligible recipients for one app on this pass.
    type Target: Send + Sync;
    /// A failure reading a page from the durable event stream.
    type Error: Send;

    /// Lists apps with eligible recipients and captures their delivery scope.
    async fn targets(&self) -> BTreeMap<i64, Self::Target>;

    /// Reads one bounded page after the supplied event ID for this recipient scope.
    async fn read_page(
        &self,
        app_id: i64,
        target: &Self::Target,
        after: i64,
    ) -> Result<Vec<P2pPeerRevocationEvent>, Self::Error>;

    /// Sends one event through the host's local connections.
    async fn deliver(&self, target: &Self::Target, event: &P2pPeerRevocationEvent) -> usize;
}

/// Polls active apps and replays retained events until the gateway shuts down.
pub async fn run_peer_revocation_delivery(
    host: &impl PeerRevocationHost,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut interval = tokio::time::interval(POLL_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut cursors = HashMap::new();
    loop {
        tokio::select! {
            biased;
            _ = shutdown.recv() => break,
            _ = interval.tick() => {}
        }
        let pending = tokio::select! {
            biased;
            _ = shutdown.recv() => break,
            pending = deliver_recent_events(host, &mut cursors) => pending,
        };
        if pending {
            interval.reset_immediately();
        }
    }
}

/// Delivers one bounded page per active app and detects whether another page may be available.
async fn deliver_recent_events(
    host: &impl PeerRevocationHost,
    cursors: &mut HashMap<i64, RevocationCursor>,
) -> bool {
    let apps = host.targets().await;
    cursors.retain(|app, _| apps.contains_key(app));
    let mut pending = false;
    for (app, target) in apps {
        let now = Instant::now();
        let cursor = cursors
            .entry(app)
            .or_insert_with(|| RevocationCursor::new(now));
        let Ok(events) = host.read_page(app, &target, cursor.after).await else {
            tracing::warn!(app_id = app, "IM peer revocation stream unavailable");
            continue;
        };
        let full = events.len() == DELIVERY_BATCH_LIMIT;
        pending |= full;
        for event in events {
            if cursor.record(event.id, now) {
                let delivered = host.deliver(&target, &event).await;
                tracing::debug!(
                    app_id = app,
                    event_id = event.id,
                    delivered,
                    "IM peer revocation delivered"
                );
            }
        }
        if !full {
            cursor.finish_pass(now);
        }
    }
    pending
}

#[cfg(test)]
mod tests {
    use super::{RevocationCursor, DEDUP_WINDOW, REPLAY_INTERVAL};
    use tokio::time::Instant;

    /// A fast commit may become visible ahead of a transaction with a lower event ID.
    #[test]
    fn replay_delivers_late_commit_once() {
        let now = Instant::now();
        let mut cursor = RevocationCursor::new(now);
        assert!(cursor.record(20, now));
        cursor.finish_pass(now);
        assert_eq!(cursor.after, 20);

        let replay = now + REPLAY_INTERVAL;
        cursor.finish_pass(replay);
        assert_eq!(cursor.after, 0);
        assert!(cursor.record(19, replay));
        assert!(!cursor.record(20, replay));
        assert_eq!(cursor.after, 20);

        cursor.finish_pass(replay + DEDUP_WINDOW);
        assert!(cursor.delivered.is_empty());
    }
}
