//! Redis cross-node delivery for committed v2 account updates.

use super::Wire2WebSocketGateway;
use crate::envelope::rpc::PgPool;
use crate::push::cluster::{ClusterPush, PUSH_CHANNEL};
use crate::updates::config::UpdatesConfig;
use crate::updates::types::{PushType, UpdateMessage, UpdatesStorageError};
use im_protocol::protocol::{uk_update, ConversationKind, ConversationRef};
use im_protocol::server::ServerStorage;
use im_protocol::ProtocolResult;
use mp_infra::cache::{CacheClient, CacheConnection};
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
}

impl RedisEnvelopeRelay {
    /// Reports whether the node is currently subscribed to peer notifications.
    pub fn is_subscribed(&self) -> bool {
        self.subscribed.load(Ordering::Relaxed)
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
        let (sender, pending) = mpsc::channel(QUEUE_CAPACITY);
        let gateway =
            Arc::new(
                self.with_postgres_envelope(pool, config, check_quota, move |message| {
                    sender.try_send(message.clone()).map_err(|_| {
                        UpdatesStorageError::Unavailable(
                            "IM envelope delivery queue unavailable".into(),
                        )
                    })
                }),
            );
        let (peer, peer_pending) = mpsc::channel(QUEUE_CAPACITY);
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
                )),
            ],
            subscribed,
        };
        (gateway, relay)
    }
}

/// Sends locally without waiting on Redis. A saturated peer queue leaves PostgreSQL as the source for catch-up.
async fn deliver_local<S: ServerStorage + 'static>(
    gateway: Weak<Wire2WebSocketGateway<S>>,
    mut pending: mpsc::Receiver<UpdateMessage>,
    peer: mpsc::Sender<UpdateMessage>,
) {
    while let Some(message) = pending.recv().await {
        let Some(gateway) = gateway.upgrade() else {
            return;
        };
        let app_id = message.app_id;
        if peer.try_send(message.clone()).is_err() {
            tracing::debug!(app_id, "IM Redis peer queue unavailable");
        }
        if gateway.deliver_committed_pts(message).await.is_err() {
            tracing::warn!(app_id, "IM local envelope delivery failed");
        }
    }
}

/// Publishes once per committed update with a bounded Redis deadline and lazy reconnect.
async fn publish_peer(
    cache: CacheClient,
    node_id: u64,
    mut pending: mpsc::Receiver<UpdateMessage>,
) {
    let mut connection: Option<CacheConnection> = None;
    while let Some(message) = pending.recv().await {
        let Ok(payload) = serde_json::to_vec(&ClusterPush::committed_pts(node_id, &message)) else {
            tracing::warn!(
                node_id,
                app_id = message.app_id,
                "could not encode IM envelope peer event"
            );
            continue;
        };
        let published = timeout(REDIS_DEADLINE, async {
            let mut active = match connection.take() {
                Some(active) => active,
                None => cache.connect().await.ok()?,
            };
            active.publish(PUSH_CHANNEL, &payload).await.ok()?;
            Some(active)
        })
        .await;
        connection = published.ok().flatten();
        tracing::debug!(
            node_id,
            app_id = message.app_id,
            published = connection.is_some(),
            "IM envelope peer publication"
        );
    }
}

/// Accepts only Redis broadcasts of well-scoped canonical account PTS from other nodes.
fn peer_update(payload: &[u8], node_id: u64) -> Option<UpdateMessage> {
    let event = serde_json::from_slice::<ClusterPush>(payload).ok()?;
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
) {
    loop {
        if let Ok(Ok(mut subscription)) =
            timeout(REDIS_DEADLINE, cache.subscribe(PUSH_CHANNEL)).await
        {
            subscribed.store(true, Ordering::Relaxed);
            tracing::debug!(node_id, "subscribed to IM envelope peer events");
            while let Ok(Some(payload)) = subscription.next_payload().await {
                let Some(message) = peer_update(&payload, node_id) else {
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
