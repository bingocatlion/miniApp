//! Redis peer delivery for the same notifications used by the local WebSocket bridge.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use mp_infra::cache::{CacheClient, CacheConnection};
use parking_lot::Mutex;
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::cluster::SharedClusterRegistry;
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::{PushNotification, WirePushNotification};

use super::ConnectionManagerPushBridge;

const CHANNEL: &str = "mp:im:cluster:push";
const QUEUE_CAPACITY: usize = 256;
const SUBSCRIBE_RETRY: Duration = Duration::from_secs(1);
const PRESENCE_DEADLINE: Duration = Duration::from_secs(1);

#[derive(serde::Serialize, serde::Deserialize)]
struct ClusterPush {
    origin: u64,
    notification: WirePushNotification,
}

/// Leaves the existing notification JSON shape intact during rolling upgrades.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum ClusterEvent {
    Push(ClusterPush),
    Presence(PresenceEvent),
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "presence")]
enum PresenceEvent {
    Query {
        request: Uuid,
        origin: u64,
        app_id: i64,
        user_id: i64,
    },
    Reply {
        request: Uuid,
        node: u64,
        devices: HashSet<i64>,
    },
}

enum Outgoing {
    Push(Box<PushNotification>),
    Presence(PresenceEvent),
}

type PresenceReplies = Mutex<HashMap<Uuid, mpsc::UnboundedSender<(u64, HashSet<i64>)>>>;

/// Removes a response subscription even when its caller times out or is cancelled.
struct PendingPresence<'a> {
    id: Uuid,
    replies: &'a PresenceReplies,
}

impl Drop for PendingPresence<'_> {
    fn drop(&mut self) {
        self.replies.lock().remove(&self.id);
    }
}

struct RedisClusterPushBridge {
    node_id: u64,
    registry: Arc<AsyncMutex<SharedClusterRegistry>>,
    local: Arc<ConnectionManagerPushBridge>,
    publish: mpsc::Sender<Outgoing>,
    replies: Arc<PresenceReplies>,
}

#[async_trait]
impl PushDeliveryBridge for RedisClusterPushBridge {
    /// Enqueues peer work without delaying local delivery or changing its result.
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        if self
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
        tokio::time::timeout(PRESENCE_DEADLINE, self.query_devices(app_id, user_id))
            .await
            .map_err(|_| "peer presence timeout")?
            .map(Some)
    }
}

impl RedisClusterPushBridge {
    /// Combines current app-scoped device sets, accepting one response per member.
    async fn query_devices(&self, app_id: i64, user_id: i64) -> Result<HashSet<i64>, &'static str> {
        // Hold the guard in the blocking task so a timed-out caller cannot leave a queue
        // of detached Redis reads contending for the registry connection.
        let registry = self.registry.clone().lock_owned().await;
        let mut expected = tokio::task::spawn_blocking(move || registry.push_presence_members())
            .await
            .map_err(|_| "membership task")?
            .ok_or("shared membership unavailable")?;
        if !expected.remove(&self.node_id) {
            return Err("local node missing from membership");
        }
        if expected.is_empty() {
            return Ok(self
                .local
                .local_online_update_devices(app_id, user_id)
                .await);
        }

        let mut devices = HashSet::new();
        let request = Uuid::now_v7();
        let (send, mut receive) = mpsc::unbounded_channel();
        self.replies.lock().insert(request, send);
        let _pending = PendingPresence {
            id: request,
            replies: &self.replies,
        };
        self.publish
            .try_send(Outgoing::Presence(PresenceEvent::Query {
                request,
                origin: self.node_id,
                app_id,
                user_id,
            }))
            .map_err(|_| "presence query queue unavailable")?;
        while !expected.is_empty() {
            let (node, present) = receive
                .recv()
                .await
                .ok_or("presence response unavailable")?;
            if expected.remove(&node) {
                devices.extend(present);
            }
        }
        devices.extend(
            self.local
                .local_online_update_devices(app_id, user_id)
                .await,
        );
        debug!(
            app_id,
            online_devices = devices.len(),
            "checked cluster IM device presence"
        );
        Ok(devices)
    }
}

/// Stops both Redis connections when the node shuts down or replaces its workers.
pub(crate) struct RedisPushTasks([JoinHandle<()>; 2]);

impl Drop for RedisPushTasks {
    /// Cancels the background reads and writes at the protocol lifecycle boundary.
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// The same node identity and registry used by the IM cluster runtime.
#[derive(Clone)]
pub(crate) struct RedisPushConfig {
    pub node_id: u64,
    pub cache: CacheClient,
    pub registry: SharedClusterRegistry,
}

/// Starts peer delivery without waiting on Redis during protocol startup.
pub(crate) fn attach(
    RedisPushConfig {
        node_id,
        cache,
        registry,
    }: RedisPushConfig,
    local: Arc<ConnectionManagerPushBridge>,
) -> (Arc<dyn PushDeliveryBridge>, RedisPushTasks) {
    let (publish, pending) = mpsc::channel(QUEUE_CAPACITY);
    let replies = Arc::new(PresenceReplies::default());
    let writer = tokio::spawn(publish_notifications(node_id, cache.clone(), pending));
    let reader = tokio::spawn(deliver_peer_notifications(
        node_id,
        cache,
        local.clone(),
        publish.clone(),
        replies.clone(),
    ));
    (
        Arc::new(RedisClusterPushBridge {
            node_id,
            registry: Arc::new(AsyncMutex::new(registry)),
            local,
            publish,
            replies,
        }),
        RedisPushTasks([writer, reader]),
    )
}

/// Sends each queued notification through the deployment's existing cache keyspace.
async fn publish_notifications(
    origin: u64,
    cache: CacheClient,
    mut pending: mpsc::Receiver<Outgoing>,
) {
    let mut connection: Option<CacheConnection> = None;
    while let Some(outgoing) = pending.recv().await {
        let event = match outgoing {
            Outgoing::Push(notification) => ClusterEvent::Push(ClusterPush {
                origin,
                notification: WirePushNotification::from_domain(&notification),
            }),
            Outgoing::Presence(presence) => ClusterEvent::Presence(presence),
        };
        let Ok(payload) = serde_json::to_vec(&event) else {
            warn!(origin, "could not encode IM cluster event");
            continue;
        };
        let mut active = match connection.take() {
            Some(active) => active,
            None => match cache.connect().await {
                Ok(active) => active,
                Err(_) => {
                    debug!(origin, "IM cluster push Redis connection unavailable");
                    continue;
                }
            },
        };
        if active.publish(CHANNEL, &payload).await.is_ok() {
            debug!(origin, "published IM cluster event");
            connection = Some(active);
        } else {
            debug!(origin, "could not publish IM cluster event");
        }
    }
}

/// Rejoins Redis after a disconnect and calls only the local bridge for received messages.
async fn deliver_peer_notifications(
    node_id: u64,
    cache: CacheClient,
    local: Arc<ConnectionManagerPushBridge>,
    publish: mpsc::Sender<Outgoing>,
    replies: Arc<PresenceReplies>,
) {
    loop {
        if let Ok(mut subscription) = cache.subscribe(CHANNEL).await {
            debug!(node_id, "subscribed to IM cluster push");
            while let Ok(Some(payload)) = subscription.next_payload().await {
                let Ok(event) = serde_json::from_slice::<ClusterEvent>(&payload) else {
                    continue;
                };
                match event {
                    ClusterEvent::Push(event) if event.origin != node_id => {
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
                    ClusterEvent::Presence(PresenceEvent::Query {
                        request,
                        origin,
                        app_id,
                        user_id,
                    }) if origin != node_id => {
                        let devices = local.local_online_update_devices(app_id, user_id).await;
                        if publish
                            .try_send(Outgoing::Presence(PresenceEvent::Reply {
                                request,
                                node: node_id,
                                devices,
                            }))
                            .is_err()
                        {
                            debug!(node_id, "IM presence reply queue unavailable");
                        }
                    }
                    ClusterEvent::Presence(PresenceEvent::Reply {
                        request,
                        node,
                        devices,
                    }) => {
                        if let Some(receiver) = replies.lock().get(&request) {
                            if receiver.send((node, devices)).is_err() {
                                debug!(node_id, "IM presence query already ended");
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        tokio::time::sleep(SUBSCRIBE_RETRY).await;
    }
}
