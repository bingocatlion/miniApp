//! Redis peer delivery for the same notifications used by the local WebSocket bridge.

use std::sync::Arc;
use std::time::Duration;

use mp_infra::cache::{CacheClient, CacheConnection};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::{PushNotification, WirePushNotification};

const CHANNEL: &str = "mp:im:cluster:push";
const QUEUE_CAPACITY: usize = 256;
const SUBSCRIBE_RETRY: Duration = Duration::from_secs(1);

#[derive(serde::Serialize, serde::Deserialize)]
struct ClusterPush {
    origin: u64,
    notification: WirePushNotification,
}

struct RedisClusterPushBridge {
    local: Arc<dyn PushDeliveryBridge>,
    publish: mpsc::Sender<PushNotification>,
}

impl PushDeliveryBridge for RedisClusterPushBridge {
    /// Enqueues peer work without delaying local delivery or changing its result.
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        if self.publish.try_send(notification.clone()).is_err() {
            debug!(
                app_id = notification.app_id,
                "IM cluster push queue unavailable"
            );
        }
        self.local.deliver_push(notification)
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

/// Starts peer delivery without waiting on Redis during protocol startup.
pub(crate) fn attach(
    node_id: u64,
    cache: CacheClient,
    local: Arc<dyn PushDeliveryBridge>,
) -> (Arc<dyn PushDeliveryBridge>, RedisPushTasks) {
    let (publish, pending) = mpsc::channel(QUEUE_CAPACITY);
    let writer = tokio::spawn(publish_notifications(node_id, cache.clone(), pending));
    let reader = tokio::spawn(deliver_peer_notifications(node_id, cache, local.clone()));
    (
        Arc::new(RedisClusterPushBridge { local, publish }),
        RedisPushTasks([writer, reader]),
    )
}

/// Sends each queued notification through the deployment's existing cache keyspace.
async fn publish_notifications(
    origin: u64,
    cache: CacheClient,
    mut pending: mpsc::Receiver<PushNotification>,
) {
    let mut connection: Option<CacheConnection> = None;
    while let Some(notification) = pending.recv().await {
        let app_id = notification.app_id;
        let Ok(payload) = serde_json::to_vec(&ClusterPush {
            origin,
            notification: WirePushNotification::from_domain(&notification),
        }) else {
            warn!(app_id, "could not encode IM cluster push");
            continue;
        };
        let mut active = match connection.take() {
            Some(active) => active,
            None => match cache.connect().await {
                Ok(active) => active,
                Err(_) => {
                    debug!(app_id, "IM cluster push Redis connection unavailable");
                    continue;
                }
            },
        };
        if active.publish(CHANNEL, &payload).await.is_ok() {
            debug!(app_id, origin, "published IM cluster push");
            connection = Some(active);
        } else {
            debug!(app_id, origin, "could not publish IM cluster push");
        }
    }
}

/// Rejoins Redis after a disconnect and calls only the local bridge for received messages.
async fn deliver_peer_notifications(
    node_id: u64,
    cache: CacheClient,
    local: Arc<dyn PushDeliveryBridge>,
) {
    loop {
        if let Ok(mut subscription) = cache.subscribe(CHANNEL).await {
            debug!(node_id, "subscribed to IM cluster push");
            while let Ok(Some(payload)) = subscription.next_payload().await {
                let Ok(event) = serde_json::from_slice::<ClusterPush>(&payload) else {
                    continue;
                };
                if event.origin == node_id {
                    continue;
                }
                let Ok(notification) = event.notification.to_domain() else {
                    continue;
                };
                let app_id = notification.app_id;
                let local = local.clone();
                let result =
                    tokio::task::spawn_blocking(move || local.deliver_push(&notification)).await;
                debug!(
                    node_id,
                    app_id,
                    delivered = matches!(result, Ok(Ok(()))),
                    "handled peer IM push"
                );
            }
        }
        tokio::time::sleep(SUBSCRIBE_RETRY).await;
    }
}
