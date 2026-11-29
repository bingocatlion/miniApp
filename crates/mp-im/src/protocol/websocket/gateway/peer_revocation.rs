//! Delivery of committed P2P revocations to this gateway's authenticated connections.

use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use im_protocol::server::{online_registry::ConnectionContext, ServerStorage};
use tokio::{
    sync::broadcast,
    time::{Instant, MissedTickBehavior},
};
use uuid::Uuid;

use super::Wire2WebSocketGateway;
use crate::{
    envelope::rpc::PgPool,
    p2p::{
        peer_certificate::postgres::PeerCertificateStoreError,
        peer_revocation::{read_recent_events, DELIVERY_BATCH_LIMIT},
    },
    tenancy,
};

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

impl<S: ServerStorage + 'static> Wire2WebSocketGateway<S> {
    /// Polls the revocation outbox while this node serves authenticated business sockets.
    pub async fn run_peer_revocation_delivery(
        &self,
        pool: PgPool,
        hosts: BTreeMap<i64, Uuid>,
        mut shutdown: broadcast::Receiver<()>,
    ) {
        let mut interval = tokio::time::interval(POLL_INTERVAL);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut cursors = HashMap::new();
        loop {
            tokio::select! {
                _ = shutdown.recv() => break,
                _ = interval.tick() => {}
            }
            let pending = tokio::select! {
                _ = shutdown.recv() => break,
                pending = self.deliver_peer_revocations(&pool, &hosts, &mut cursors) => pending,
            };
            if pending {
                interval.reset_immediately();
            }
        }
    }

    /// Delivers one bounded page for each configured host with eligible local sockets.
    async fn deliver_peer_revocations(
        &self,
        pool: &PgPool,
        hosts: &BTreeMap<i64, Uuid>,
        cursors: &mut HashMap<i64, RevocationCursor>,
    ) -> bool {
        let registry = self.server.read().await.online_registry().clone();
        let mut recipients = BTreeMap::<_, Vec<ConnectionContext>>::new();
        for link in registry.pushable_platform_connections() {
            let Some(app) = link.app_id else { continue };
            let tenant = link
                .tenant_id
                .as_deref()
                .and_then(|id| Uuid::parse_str(id).ok());
            if tenant.is_some() && hosts.get(&app) == tenant.as_ref() {
                recipients.entry(app).or_default().push(link);
            }
        }
        cursors.retain(|app, _| recipients.contains_key(app));
        let mut pending = false;
        for (app, links) in recipients {
            let tenant = hosts[&app];
            let now = Instant::now();
            let cursor = cursors
                .entry(app)
                .or_insert_with(|| RevocationCursor::new(now));
            let after = cursor.after;
            let pool = pool.clone();
            let result = tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                tenancy::run_for_tenant(&mut conn, tenant, |conn| {
                    Ok::<_, PeerCertificateStoreError>(read_recent_events(
                        conn, tenant, app, after,
                    )?)
                })
            })
            .await;
            let Ok(Ok(events)) = result else {
                tracing::warn!(app_id = app, "IM peer revocation stream unavailable");
                continue;
            };
            let full = events.len() == DELIVERY_BATCH_LIMIT;
            pending |= full;
            for event in events {
                if !cursor.record(event.id, now) {
                    continue;
                }
                let mut delivered = 0;
                let server = self.server.read().await;
                for link in &links {
                    if let Some(account) = link.user_id {
                        let result = server
                            .send_update_to_connection(
                                account,
                                &link.connection_id,
                                event.update_for(account),
                            )
                            .await;
                        delivered += usize::from(result.is_ok());
                    }
                }
                tracing::debug!(
                    app_id = app,
                    event_id = event.id,
                    delivered,
                    "IM peer revocation delivered"
                );
            }
            if !full {
                cursor.finish_pass(now);
            }
        }
        pending
    }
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
