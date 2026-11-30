//! Redis peer delivery for the same notifications used by the local WebSocket bridge.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use super::cluster::{publish_peer_payload, ClusterPush, PUSH_CHANNEL as CHANNEL};
use super::delivery_bridge::push_targets;
use super::device_presence::{ClusterDevicePresence, LocalDevicePresence, PresenceEvent};
use async_trait::async_trait;
use mp_infra::cache::{CacheClient, CacheConnection};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::cluster::SharedClusterRegistry;
use crate::p2p::call::P2pCallRelay;
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::{PushNotification, WirePushNotification};

use crate::p2p::call::redis::{CallRelayEvent, RedisCallRelay};

const QUEUE_CAPACITY: usize = 256;
const SUBSCRIBE_RETRY: Duration = Duration::from_secs(1);
const PRESENCE_DEADLINE: Duration = Duration::from_secs(1);
const EXTERNAL_PUSH_CLAIM_TTL_SECONDS: u64 = 7 * 24 * 60 * 60;

/// Selects which peers still need the notification after the initial event bus delivery.
#[derive(Clone)]
pub enum PeerPushRouting {
    Redis,
    Nats(Option<String>),
}

impl PeerPushRouting {
    /// Matches only peers sharing the winning NATS subscription, or Redis-only peers.
    fn receives_from(&self, nats_group: Option<&str>) -> bool {
        match self {
            Self::Redis => nats_group.is_none(),
            Self::Nats(Some(group)) => Some(group.as_str()) == nats_group,
            Self::Nats(None) => false,
        }
    }
}

/// Leaves the existing notification JSON shape intact during rolling upgrades.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum ClusterEvent {
    Push(ClusterPush),
    Presence(PresenceEvent),
    CallRelay(CallRelayEvent),
}

enum Outgoing {
    Push(Box<PushNotification>),
    Presence(PresenceEvent),
    CallRelay(CallRelayEvent),
}

/// Redis peer relay around an injected local push bridge.
pub struct RedisClusterPushBridge<L> {
    registry: SharedClusterRegistry,
    local: Arc<L>,
    publish: mpsc::Sender<Outgoing>,
    presence: Arc<ClusterDevicePresence>,
    routing: PeerPushRouting,
    cache: CacheClient,
    calls: Arc<RedisCallRelay>,
}

#[async_trait]
impl<L: Send + Sync> P2pCallRelay for RedisClusterPushBridge<L> {
    /// Reuses the common app-scoped online probe.
    async fn is_online(&self, app_id: i64, account_id: i64, device_id: i64) -> bool {
        self.calls.is_online(app_id, account_id, device_id).await
    }

    /// Reuses the common peer acknowledgement and deadline.
    async fn send(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        expires_at: i64,
        update: im_protocol::protocol::uk_update::Kind,
    ) -> bool {
        self.calls
            .send(app_id, account_id, device_id, expires_at, update)
            .await
    }
}

#[async_trait]
impl<L: PushDeliveryBridge> PushDeliveryBridge for RedisClusterPushBridge<L> {
    /// Enqueues peer work without delaying local delivery or changing its result.
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        push_targets(notification)?;
        if !matches!(self.routing, PeerPushRouting::Nats(None))
            && self
                .publish
                .try_send(Outgoing::Push(Box::new(notification.clone())))
                .is_err()
        {
            debug!(
                app_id = notification.app_id,
                "IM cluster push queue unavailable"
            );
        }
        self.local.deliver_push(notification)
    }

    /// Requires a live response from every registered node which may still own a socket.
    async fn online_update_devices(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<HashSet<i64>>, &'static str> {
        self.presence
            .online_devices(&self.registry, app_id, user_id)
            .await
            .map(Some)
    }

    /// Shares one bounded claim across all NATS subscriptions and redeliveries.
    async fn claim_external_push(&self, delivery_key: &str) -> Result<bool, &'static str> {
        if matches!(self.routing, PeerPushRouting::Redis) {
            return Ok(true);
        }
        let key = format!(
            "mp:im:cluster:external-push:{:x}",
            Sha256::digest(delivery_key)
        );
        tokio::time::timeout(PRESENCE_DEADLINE, async {
            self.cache
                .connect()
                .await?
                .set_if_absent(&key, b"1", Some(EXTERNAL_PUSH_CLAIM_TTL_SECONDS))
                .await
        })
        .await
        .map_err(|_| "external push claim timeout")?
        .map_err(|_| "external push claim unavailable")
    }
}

/// Owns the writer and subscriber for one peer relay.
pub struct RedisPushTasks {
    stop: watch::Sender<bool>,
    workers: AsyncMutex<[Option<JoinHandle<()>>; 2]>,
}

impl RedisPushTasks {
    /// Stops Redis intake and waits for any already-started synchronous local delivery.
    pub async fn shutdown(&self) {
        self.stop.send_replace(true);
        let mut workers = self.workers.lock().await;
        for worker in workers.iter_mut() {
            if let Some(handle) = worker {
                // Awaiting by reference keeps the handle available if the waiter is cancelled.
                if handle.await.is_err() {
                    warn!("IM Redis peer worker exited unexpectedly before shutdown");
                }
                *worker = None;
            }
        }
    }
}

impl Drop for RedisPushTasks {
    /// Requests cancellation even when the owner releases the workers without awaiting shutdown.
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

/// The same node identity and registry used by the IM cluster runtime.
#[derive(Clone)]
pub struct RedisPushConfig {
    pub node_id: u64,
    pub cache: CacheClient,
    pub registry: SharedClusterRegistry,
    pub routing: PeerPushRouting,
}

/// Starts peer delivery without waiting on Redis during protocol startup.
pub fn attach<L: PushDeliveryBridge + LocalDevicePresence + 'static>(
    RedisPushConfig {
        node_id,
        cache,
        registry,
        routing,
    }: RedisPushConfig,
    local: Arc<L>,
    local_calls: Arc<dyn P2pCallRelay>,
) -> (Arc<RedisClusterPushBridge<L>>, RedisPushTasks) {
    let (publish, pending) = mpsc::channel(QUEUE_CAPACITY);
    let presence = Arc::new(ClusterDevicePresence::new(node_id, local.clone(), {
        let publish = publish.clone();
        move |event| {
            publish
                .try_send(Outgoing::Presence(event))
                .map_err(|_| "presence publication queue unavailable")
        }
    }));
    let calls = Arc::new(RedisCallRelay::new(node_id, local_calls, {
        let publish = publish.clone();
        move |event| publish.try_send(Outgoing::CallRelay(event)).map_err(|_| ())
    }));
    let nats_group = match &routing {
        PeerPushRouting::Nats(group) => group.clone(),
        PeerPushRouting::Redis => None,
    };
    let (stop, cancellation) = watch::channel(false);
    let writer = tokio::spawn(publish_notifications(
        node_id,
        cache.clone(),
        nats_group,
        pending,
        cancellation.clone(),
    ));
    let reader = tokio::spawn(deliver_peer_notifications(
        node_id,
        cache.clone(),
        local.clone(),
        presence.clone(),
        routing.clone(),
        calls.clone(),
        cancellation,
    ));
    (
        Arc::new(RedisClusterPushBridge {
            registry,
            local,
            publish,
            presence,
            routing,
            cache,
            calls,
        }),
        RedisPushTasks {
            stop,
            workers: AsyncMutex::new([Some(writer), Some(reader)]),
        },
    )
}

/// Gives a requested stop priority over Redis I/O and queue intake.
async fn until_stopped<T>(
    stop: &mut watch::Receiver<bool>,
    operation: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = stop.wait_for(|stopped| *stopped) => None,
        value = operation => Some(value),
    }
}

/// Sends each queued notification through the deployment's existing cache keyspace.
async fn publish_notifications(
    origin: u64,
    cache: CacheClient,
    nats_group: Option<String>,
    mut pending: mpsc::Receiver<Outgoing>,
    mut stop: watch::Receiver<bool>,
) {
    let mut connection: Option<CacheConnection> = None;
    while let Some(Some(outgoing)) = until_stopped(&mut stop, pending.recv()).await {
        let event = match outgoing {
            Outgoing::Push(notification) => ClusterEvent::Push(ClusterPush {
                origin,
                nats_group: nats_group.clone(),
                notification: WirePushNotification::from_domain(&notification),
            }),
            Outgoing::Presence(presence) => ClusterEvent::Presence(presence),
            Outgoing::CallRelay(event) => ClusterEvent::CallRelay(event),
        };
        let is_presence = matches!(&event, ClusterEvent::Presence(_));
        let Ok(payload) = serde_json::to_vec(&event) else {
            warn!(origin, "could not encode IM cluster event");
            continue;
        };
        let Some(result) = until_stopped(
            &mut stop,
            publish_peer_payload(&cache, connection.take(), &payload, is_presence),
        )
        .await
        else {
            return;
        };
        connection = result.ok();
        debug!(
            origin,
            published = connection.is_some(),
            "IM cluster event publication"
        );
    }
}

/// Rejoins Redis after a disconnect and calls only the local bridge for received messages.
async fn deliver_peer_notifications<L: PushDeliveryBridge + 'static>(
    node_id: u64,
    cache: CacheClient,
    local: Arc<L>,
    presence: Arc<ClusterDevicePresence>,
    routing: PeerPushRouting,
    calls: Arc<RedisCallRelay>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        let Some(subscribe) = until_stopped(&mut stop, cache.subscribe(CHANNEL)).await else {
            return;
        };
        if let Ok(mut subscription) = subscribe {
            debug!(node_id, "subscribed to IM cluster push");
            loop {
                let Some(payload) = until_stopped(&mut stop, subscription.next_payload()).await
                else {
                    return;
                };
                let Ok(Some(payload)) = payload else { break };
                let Ok(event) = serde_json::from_slice::<ClusterEvent>(&payload) else {
                    continue;
                };
                match event {
                    ClusterEvent::Push(event)
                        if event.origin != node_id
                            && routing.receives_from(event.nats_group.as_deref()) =>
                    {
                        let Ok(notification) = event.notification.to_domain() else {
                            continue;
                        };
                        let app_id = notification.app_id;
                        let local = local.clone();
                        let result =
                            tokio::task::spawn_blocking(move || local.deliver_push(&notification))
                                .await;
                        debug!(
                            node_id,
                            app_id,
                            delivered = matches!(result, Ok(Ok(()))),
                            "handled peer IM push"
                        );
                    }
                    ClusterEvent::Presence(event) => {
                        if until_stopped(&mut stop, presence.receive(event))
                            .await
                            .is_none()
                        {
                            return;
                        }
                    }
                    ClusterEvent::CallRelay(event) => {
                        if until_stopped(&mut stop, calls.receive(event))
                            .await
                            .is_none()
                        {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
        if until_stopped(&mut stop, tokio::time::sleep(SUBSCRIBE_RETRY))
            .await
            .is_none()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::InMemoryClusterRegistry;
    use crate::updates::types::PushType;
    use mp_infra::cache::CacheKeyspace;
    use std::sync::{mpsc as blocking_mpsc, Mutex};

    /// Records dispatch and holds the first matching call across shutdown.
    struct RecordingLocal {
        delivered: mpsc::UnboundedSender<i64>,
        release: Mutex<Option<blocking_mpsc::Receiver<()>>>,
    }

    impl PushDeliveryBridge for RecordingLocal {
        /// Sends a receipt before waiting for the test to release an in-flight notification.
        fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
            self.delivered.send(notification.user_id).unwrap();
            if notification.user_id == 23 {
                if let Some(release) = self.release.lock().unwrap().take() {
                    let _ = release.recv_timeout(Duration::from_secs(3));
                }
            }
            Ok(())
        }
    }

    #[async_trait]
    impl LocalDevicePresence for RecordingLocal {
        /// Supplies an empty local presence set for this relay fixture.
        async fn devices(&self, _app_id: i64, _user_id: i64) -> Result<HashSet<i64>, &'static str> {
            Ok(HashSet::new())
        }
    }

    #[async_trait]
    impl P2pCallRelay for RecordingLocal {
        /// This fixture has no eligible call connections.
        async fn is_online(&self, _app_id: i64, _account_id: i64, _device_id: i64) -> bool {
            false
        }

        /// Leaves P2P delivery unused in the notification test.
        async fn send(
            &self,
            _app_id: i64,
            _account_id: i64,
            _device_id: i64,
            _expires_at: i64,
            _update: im_protocol::protocol::uk_update::Kind,
        ) -> bool {
            false
        }
    }

    /// Sends a peer packet using the legacy JSON envelope.
    async fn send_peer(cache: &mut CacheConnection, origin: u64, group: &str, user_id: i64) {
        let event = ClusterPush {
            origin,
            nats_group: Some(group.into()),
            notification: WirePushNotification::from_domain(&PushNotification {
                app_id: 7,
                user_id,
                device_ids: vec![22],
                push_type: PushType::Realtime,
                update_message: None,
                seq: None,
            }),
        };
        cache
            .publish(CHANNEL, &serde_json::to_vec(&event).unwrap())
            .await
            .unwrap();
    }

    /// Checks Redis echo and group isolation and verifies shutdown waits for an active local delivery.
    #[tokio::test]
    #[ignore = "requires a disposable MP_TEST_REDIS_URL"]
    async fn redis_relay_filters_peers_and_waits_for_an_active_delivery_on_shutdown() {
        let url = std::env::var("MP_TEST_REDIS_URL").expect("disposable Redis fixture URL");
        let prefix = format!("mp:im-peer-{}:", uuid::Uuid::new_v4());
        let cache =
            CacheClient::open(&url, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
        let mut peer = cache.connect().await.unwrap();
        let (delivered, mut receipts) = mpsc::unbounded_channel();
        let (release_tx, release_rx) = blocking_mpsc::channel();
        let local = Arc::new(RecordingLocal {
            delivered,
            release: Mutex::new(Some(release_rx)),
        });
        let (bridge, tasks) = attach(
            RedisPushConfig {
                node_id: 1,
                cache,
                registry: Arc::new(InMemoryClusterRegistry::new(1, "node-one".into(), 1)),
                routing: PeerPushRouting::Nats(Some("shared".into())),
            },
            local.clone(),
            local,
        );

        let user = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                send_peer(&mut peer, 1, "shared", 17).await;
                send_peer(&mut peer, 2, "other", 19).await;
                send_peer(&mut peer, 2, "shared", 23).await;
                if let Ok(user) =
                    tokio::time::timeout(Duration::from_millis(20), receipts.recv()).await
                {
                    return user;
                }
            }
        })
        .await
        .expect("matching peer should deliver after subscribing");
        assert_eq!(user, Some(23));

        let tasks = Arc::new(tasks);
        let first_waiter = Arc::clone(&tasks);
        let mut shutdown = tokio::spawn(async move { first_waiter.shutdown().await });
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut shutdown)
                .await
                .is_err(),
            "shutdown must wait while the local delivery is active"
        );
        shutdown.abort();
        assert!(shutdown.await.unwrap_err().is_cancelled());
        let mut retry = tokio::spawn(async move { tasks.shutdown().await });
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut retry)
                .await
                .is_err(),
            "cancelling a shutdown waiter must not detach the active delivery"
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), retry)
            .await
            .unwrap()
            .unwrap();
        assert!(
            bridge.publish.is_closed(),
            "shutdown must close the peer publication queue"
        );
        send_peer(&mut peer, 2, "shared", 29).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(100), receipts.recv())
                .await
                .is_err()
        );
    }
}
