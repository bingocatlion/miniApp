//! Cross-node device presence for gateways sharing the Redis peer protocol.

use crate::cluster::SharedClusterRegistry;
use async_trait::async_trait;
use im_protocol::server::{MessageServer, OnlineDeviceRegistry, ServerStorage};
use parking_lot::Mutex;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, Mutex as AsyncMutex, RwLock};
use uuid::Uuid;

const PRESENCE_DEADLINE: Duration = Duration::from_secs(1);

/// Presence variants on the existing namespaced IM peer channel.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "presence")]
pub enum PresenceEvent {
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

/// Reads the local node's authenticated socket registry.
#[async_trait]
pub trait LocalDevicePresence: Send + Sync {
    /// Returns devices accepting updates for the account in this app.
    async fn devices(&self, app_id: i64, user_id: i64) -> Result<HashSet<i64>, &'static str>;
}

/// Reads only normal update connections in the application's scope.
pub async fn local_online_update_devices<S: ServerStorage>(
    message_server: &RwLock<MessageServer<S>>,
    app_id: i64,
    user_id: i64,
) -> HashSet<i64> {
    let server = message_server.read().await;
    online_update_device_ids(server.online_registry(), app_id, user_id)
}

/// Returns the local devices with live update connections in the given app and account.
pub fn online_update_device_ids(
    registry: &OnlineDeviceRegistry,
    app_id: i64,
    user_id: i64,
) -> HashSet<i64> {
    let devices = registry
        .normal_connections_for_user_for_app(user_id, app_id)
        .into_iter()
        .map(|connection| connection.device_id)
        .collect::<HashSet<_>>();
    tracing::trace!(
        app_id,
        user_id,
        device_count = devices.len(),
        "resolved local online update devices"
    );
    devices
}

type PresenceReplies = Mutex<HashMap<Uuid, mpsc::UnboundedSender<(u64, HashSet<i64>)>>>;

/// Releases a request's reply slot when the query completes, times out or is cancelled.
struct PendingPresence<'a> {
    id: Uuid,
    replies: &'a PresenceReplies,
}

impl Drop for PendingPresence<'_> {
    fn drop(&mut self) {
        self.replies.lock().remove(&self.id);
    }
}

/// Aggregates scoped device sets using the gateway's existing peer publisher and subscriber.
pub struct ClusterDevicePresence {
    node_id: u64,
    local: Arc<dyn LocalDevicePresence>,
    publish: Box<dyn Fn(PresenceEvent) -> Result<(), &'static str> + Send + Sync>,
    replies: PresenceReplies,
    membership_read: Arc<AsyncMutex<()>>,
}

impl ClusterDevicePresence {
    /// Attaches the node's normal-connection lookup and bounded peer publication queue.
    pub fn new(
        node_id: u64,
        local: Arc<dyn LocalDevicePresence>,
        publish: impl Fn(PresenceEvent) -> Result<(), &'static str> + Send + Sync + 'static,
    ) -> Self {
        Self {
            node_id,
            local,
            publish: Box::new(publish),
            replies: Mutex::default(),
            membership_read: Arc::new(AsyncMutex::new(())),
        }
    }

    /// Returns a complete device view or fails when any potentially online node cannot answer.
    pub async fn online_devices(
        &self,
        registry: &SharedClusterRegistry,
        app_id: i64,
        user_id: i64,
    ) -> Result<HashSet<i64>, &'static str> {
        tokio::time::timeout(
            PRESENCE_DEADLINE,
            self.query_devices(registry, app_id, user_id),
        )
        .await
        .map_err(|_| "peer presence timeout")?
    }

    /// Requires one response per member in the shared registry snapshot.
    async fn query_devices(
        &self,
        registry: &SharedClusterRegistry,
        app_id: i64,
        user_id: i64,
    ) -> Result<HashSet<i64>, &'static str> {
        // Keep the guard in the blocking task even if the caller has already timed out.
        let guard = Arc::clone(&self.membership_read).lock_owned().await;
        let registry = Arc::clone(registry);
        let mut expected = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            registry.push_presence_members()
        })
        .await
        .map_err(|_| "membership task")?
        .ok_or("shared membership unavailable")?;
        if !expected.remove(&self.node_id) {
            return Err("local node missing from membership");
        }
        if expected.is_empty() {
            return self.local.devices(app_id, user_id).await;
        }

        let mut devices = HashSet::new();
        let request = Uuid::new_v4();
        let (send, mut receive) = mpsc::unbounded_channel();
        self.replies.lock().insert(request, send);
        let _pending = PendingPresence {
            id: request,
            replies: &self.replies,
        };
        (self.publish)(PresenceEvent::Query {
            request,
            origin: self.node_id,
            app_id,
            user_id,
        })?;
        while !expected.is_empty() {
            let (node, present) = receive
                .recv()
                .await
                .ok_or("presence response unavailable")?;
            if expected.remove(&node) {
                devices.extend(present);
            }
        }
        devices.extend(self.local.devices(app_id, user_id).await?);
        tracing::debug!(
            app_id,
            online_devices = devices.len(),
            "checked cluster IM device presence"
        );
        Ok(devices)
    }

    /// Answers peer queries and forwards replies to the corresponding local requester.
    pub async fn receive(&self, event: PresenceEvent) {
        match event {
            PresenceEvent::Query {
                request,
                origin,
                app_id,
                user_id,
            } if origin != self.node_id => {
                let result = match self.local.devices(app_id, user_id).await {
                    Ok(devices) => (self.publish)(PresenceEvent::Reply {
                        request,
                        node: self.node_id,
                        devices,
                    }),
                    Err(reason) => Err(reason),
                };
                if let Err(reason) = result {
                    tracing::debug!(
                        node_id = self.node_id,
                        reason,
                        "IM presence reply unavailable"
                    );
                }
            }
            PresenceEvent::Reply {
                request,
                node,
                devices,
            } => {
                if let Some(receiver) = self.replies.lock().get(&request) {
                    if receiver.send((node, devices)).is_err() {
                        tracing::debug!(node_id = self.node_id, "IM presence query already ended");
                    }
                }
            }
            _ => {}
        }
    }
}
