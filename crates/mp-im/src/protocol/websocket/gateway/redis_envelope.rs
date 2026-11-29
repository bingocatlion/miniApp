//! Redis cross-node delivery for committed v2 account updates.

use super::Wire2WebSocketGateway;
use crate::envelope::rpc::PgPool;
use crate::p2p::call::{
    redis::{CallRelayEvent, RedisCallRelay},
    socket::{deliver_local_call, is_call_device_online},
    P2pCallRelay,
};
use crate::push::cluster::{publish_peer_payload, ClusterPush, PUSH_CHANNEL};
use crate::push::device_presence::{
    local_online_update_devices, ClusterDevicePresence, LocalDevicePresence, PresenceEvent,
};
use crate::updates::config::UpdatesConfig;
use crate::updates::types::{PushType, UpdateMessage, UpdatesStorageError};
use im_protocol::protocol::{uk_update, ConversationKind, ConversationRef};
use im_protocol::server::ServerStorage;
use im_protocol::ProtocolResult;
use mp_infra::cache::{CacheClient, CacheConnection};
use std::collections::HashSet;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Weak,
};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

const QUEUE_CAPACITY: usize = 256;
const REDIS_DEADLINE: Duration = Duration::from_secs(1);
const SUBSCRIBE_RETRY: Duration = Duration::from_secs(1);

/// Owns local delivery, Redis publication and Redis subscription tasks for one node.
pub struct RedisEnvelopeRelay {
    tasks: [JoinHandle<()>; 3],
    subscribed: Arc<AtomicBool>,
    presence: Arc<ClusterDevicePresence>,
    calls: Arc<RedisCallRelay>,
}

impl RedisEnvelopeRelay {
    /// Reports whether the node is currently subscribed to peer notifications.
    pub fn is_subscribed(&self) -> bool {
        self.subscribed.load(Ordering::Relaxed)
    }

    /// Shares the cluster device view with first-attempt and retry delivery workers.
    pub fn device_presence(&self) -> Arc<ClusterDevicePresence> {
        Arc::clone(&self.presence)
    }

    /// Connects call RPCs to the same node identity, publisher and subscription.
    pub fn call_relay(&self) -> Arc<dyn P2pCallRelay> {
        self.calls.clone()
    }
}

impl Drop for RedisEnvelopeRelay {
    /// Stops this node's delivery tasks and releases its Redis connections.
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct GatewayDevicePresence<S: ServerStorage + 'static>(Weak<Wire2WebSocketGateway<S>>);

/// Holds the serving sockets without keeping the gateway alive through its RPC registry.
struct GatewayCallSockets<S: ServerStorage + 'static>(Weak<Wire2WebSocketGateway<S>>);

#[async_trait::async_trait]
impl<S: ServerStorage + 'static> P2pCallRelay for GatewayCallSockets<S> {
    /// Checks the authenticated local registry for this call destination.
    async fn is_online(&self, app: i64, account: i64, device: i64) -> bool {
        let Some(gateway) = self.0.upgrade() else {
            return false;
        };
        let server = gateway.message_server().read().await;
        is_call_device_online(&server, app, account, device)
    }

    /// Reports success only after a local socket accepts the encoded call update.
    async fn send(
        &self,
        app: i64,
        account: i64,
        device: i64,
        expires_at: i64,
        update: uk_update::Kind,
    ) -> bool {
        let Some(gateway) = self.0.upgrade() else {
            return false;
        };
        let server = gateway.message_server().read().await;
        deliver_local_call(&server, app, account, device, expires_at, update).await
    }
}

#[async_trait::async_trait]
impl<S: ServerStorage + 'static> LocalDevicePresence for GatewayDevicePresence<S> {
    /// Reads app-scoped update connections from the live gateway.
    async fn devices(&self, app_id: i64, user_id: i64) -> Result<HashSet<i64>, &'static str> {
        let gateway = self
            .0
            .upgrade()
            .ok_or("local IM device registry unavailable")?;
        Ok(local_online_update_devices(gateway.message_server(), app_id, user_id).await)
    }
}

enum PeerPublication {
    AccountPts(Box<UpdateMessage>),
    Presence(PresenceEvent),
    Call(CallRelayEvent),
}

/// Reuses both wire variants emitted by compatibility nodes.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum PeerEvent {
    Push(ClusterPush),
    Presence(PresenceEvent),
    Call(CallRelayEvent),
}

impl<S: ServerStorage + 'static> Wire2WebSocketGateway<S> {
    /// Starts the PostgreSQL envelope methods and a Redis relay using this node's cluster identity.
    /// The caller retains the relay handle until the node shuts down.
    pub fn with_redis_envelope(
        self,
        pool: PgPool,
        config: UpdatesConfig,
        check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
        cache: CacheClient,
        node_id: u64,
    ) -> (Arc<Self>, RedisEnvelopeRelay) {
        self.with_redis_envelope_observer(pool, config, check_quota, cache, node_id, |_| {})
    }

    /// Attaches a nonblocking observer for locally committed updates alongside Redis delivery.
    pub fn with_redis_envelope_observer(
        self,
        pool: PgPool,
        config: UpdatesConfig,
        check_quota: impl Fn(i64) -> ProtocolResult<()> + Send + Sync + 'static,
        cache: CacheClient,
        node_id: u64,
        observe: impl Fn(&UpdateMessage) + Send + Sync + 'static,
    ) -> (Arc<Self>, RedisEnvelopeRelay) {
        let (sender, pending) = mpsc::channel(QUEUE_CAPACITY);
        let gateway =
            Arc::new(
                self.with_postgres_envelope(pool, config, check_quota, move |message| {
                    observe(message);
                    sender.try_send(message.clone()).map_err(|_| {
                        UpdatesStorageError::Unavailable(
                            "IM envelope delivery queue unavailable".into(),
                        )
                    })
                }),
            );
        let (peer, peer_pending) = mpsc::channel(QUEUE_CAPACITY);
        let presence = Arc::new(ClusterDevicePresence::new(
            node_id,
            Arc::new(GatewayDevicePresence(Arc::downgrade(&gateway))),
            {
                let peer = peer.clone();
                move |event| {
                    peer.try_send(PeerPublication::Presence(event))
                        .map_err(|_| "presence publication queue unavailable")
                }
            },
        ));
        let calls = Arc::new(RedisCallRelay::new(
            node_id,
            Arc::new(GatewayCallSockets(Arc::downgrade(&gateway))),
            {
                let peer = peer.clone();
                move |event| peer.try_send(PeerPublication::Call(event)).map_err(|_| ())
            },
        ));
        let subscribed = Arc::new(AtomicBool::new(false));
        let relay = RedisEnvelopeRelay {
            tasks: [
                tokio::spawn(deliver_local(Arc::downgrade(&gateway), pending, peer)),
                tokio::spawn(publish_peer(cache.clone(), node_id, peer_pending)),
                tokio::spawn(receive_peer(
                    Arc::downgrade(&gateway),
                    cache,
                    node_id,
                    subscribed.clone(),
                    Arc::clone(&presence),
                    Arc::clone(&calls),
                )),
            ],
            subscribed,
            presence,
            calls,
        };
        (gateway, relay)
    }
}

/// Sends locally without waiting on Redis. A saturated peer queue leaves PostgreSQL as the source for catch-up.
async fn deliver_local<S: ServerStorage + 'static>(
    gateway: Weak<Wire2WebSocketGateway<S>>,
    mut pending: mpsc::Receiver<UpdateMessage>,
    peer: mpsc::Sender<PeerPublication>,
) {
    while let Some(message) = pending.recv().await {
        let Some(gateway) = gateway.upgrade() else {
            return;
        };
        let app_id = message.app_id;
        if peer
            .try_send(PeerPublication::AccountPts(Box::new(message.clone())))
            .is_err()
        {
            tracing::debug!(app_id, "IM Redis peer queue unavailable");
        }
        if gateway.deliver_committed_pts(message).await.is_err() {
            tracing::warn!(app_id, "IM local envelope delivery failed");
        }
    }
}

/// Publishes updates and presence messages with a bounded Redis deadline and lazy reconnect.
async fn publish_peer(
    cache: CacheClient,
    node_id: u64,
    mut pending: mpsc::Receiver<PeerPublication>,
) {
    let mut connection: Option<CacheConnection> = None;
    while let Some(event) = pending.recv().await {
        let is_presence = matches!(&event, PeerPublication::Presence(_));
        let (app_id, payload) = match event {
            PeerPublication::AccountPts(message) => (
                Some(message.app_id),
                serde_json::to_vec(&ClusterPush::committed_pts(node_id, &message)),
            ),
            PeerPublication::Presence(event) => (None, serde_json::to_vec(&event)),
            PeerPublication::Call(event) => (None, serde_json::to_vec(&event)),
        };
        let Ok(payload) = payload else {
            tracing::warn!(node_id, app_id, "could not encode IM envelope peer event");
            continue;
        };
        connection = timeout(
            REDIS_DEADLINE,
            publish_peer_payload(&cache, connection.take(), &payload, is_presence),
        )
        .await
        .ok()
        .and_then(Result::ok);
        tracing::debug!(
            node_id,
            app_id,
            published = connection.is_some(),
            "IM envelope peer publication"
        );
    }
}

/// Accepts only Redis broadcasts of well-scoped canonical account PTS from other nodes.
fn peer_update(event: ClusterPush, node_id: u64) -> Option<UpdateMessage> {
    if event.origin == node_id || event.nats_group.is_some() {
        return None;
    }
    let notification = event.notification.to_domain().ok()?;
    let message = notification.update_message?;
    if notification.push_type != PushType::PtsUpdate
        || !notification.device_ids.is_empty()
        || notification.app_id != message.app_id
        || notification.user_id != message.user_id
        || message.app_id <= 0
        || message.user_id <= 0
        || message.channel_id.is_some()
        || message.target_device_id.is_some()
        || message.pts <= 0
    {
        return None;
    }
    let matches_account_pts = match message.update.kind.as_ref() {
        Some(uk_update::Kind::UpdateMessage(update)) => update.pts == message.pts,
        Some(uk_update::Kind::UpdateReadHistoryInbox(receipt)) => {
            receipt.pts == message.pts
                && valid_read_receipt(
                    &message,
                    receipt.conversation.as_ref(),
                    receipt.max_conv_seq,
                )
        }
        Some(uk_update::Kind::UpdateReadHistoryOutbox(receipt)) => {
            receipt.pts == message.pts
                && valid_read_receipt(
                    &message,
                    receipt.conversation.as_ref(),
                    receipt.max_conv_seq,
                )
        }
        _ => false,
    };
    matches_account_pts.then_some(message)
}

/// Checks that a peer receipt identifies a canonical DM for its recipient account.
fn valid_read_receipt(
    message: &UpdateMessage,
    conversation: Option<&ConversationRef>,
    max_conv_seq: i64,
) -> bool {
    max_conv_seq > 0
        && conversation.is_some_and(|conversation| {
            conversation.kind == ConversationKind::Dm as i32
                && conversation.id == 0
                && conversation.user_lo > 0
                && conversation.user_hi >= conversation.user_lo
                && [conversation.user_lo, conversation.user_hi].contains(&message.user_id)
        })
}

/// Rejoins the shared channel after disconnect and delivers only to this node's local registry.
async fn receive_peer<S: ServerStorage + 'static>(
    gateway: Weak<Wire2WebSocketGateway<S>>,
    cache: CacheClient,
    node_id: u64,
    subscribed: Arc<AtomicBool>,
    presence: Arc<ClusterDevicePresence>,
    calls: Arc<RedisCallRelay>,
) {
    loop {
        if let Ok(Ok(mut subscription)) =
            timeout(REDIS_DEADLINE, cache.subscribe(PUSH_CHANNEL)).await
        {
            subscribed.store(true, Ordering::Relaxed);
            tracing::debug!(node_id, "subscribed to IM envelope peer events");
            while let Ok(Some(payload)) = subscription.next_payload().await {
                let Ok(event) = serde_json::from_slice::<PeerEvent>(&payload) else {
                    continue;
                };
                let message = match event {
                    PeerEvent::Push(event) => peer_update(event, node_id),
                    PeerEvent::Presence(event) => {
                        presence.receive(event).await;
                        continue;
                    }
                    PeerEvent::Call(event) => {
                        calls.receive(event).await;
                        continue;
                    }
                };
                let Some(message) = message else {
                    continue;
                };
                let Some(gateway) = gateway.upgrade() else {
                    return;
                };
                let app_id = message.app_id;
                let delivered = gateway.deliver_committed_pts(message).await;
                tracing::debug!(
                    node_id,
                    app_id,
                    delivered = delivered.unwrap_or(0),
                    "handled IM envelope peer event"
                );
            }
            subscribed.store(false, Ordering::Relaxed);
        }
        sleep(SUBSCRIBE_RETRY).await;
    }
}
