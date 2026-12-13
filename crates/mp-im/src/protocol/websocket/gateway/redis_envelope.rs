//! Redis cross-node delivery for committed v2 account updates and transient typing.

use super::Wire2WebSocketGateway;
use crate::envelope::rpc::PgPool;
use crate::groups::MAX_GROUP_TYPING_RECIPIENTS;
use crate::p2p::call::{
    redis::{CallRelayEvent, RedisCallRelay},
    socket::{deliver_local_call, is_call_device_online},
    P2pCallRelay,
};
use crate::protocol::typing::postgres::PostgresTypingHandler;
use crate::push::cluster::{publish_peer_payload, ClusterPush, PUSH_CHANNEL};
use crate::push::device_presence::{
    online_update_device_ids, ClusterDevicePresence, LocalDevicePresence, PresenceEvent,
};
use crate::updates::computation::push_builder::build_updates_packet;
use crate::updates::config::UpdatesConfig;
use crate::updates::types::{
    PushNotification, PushType, UpdateMessage, UpdatesStorageError, WirePushNotification,
};
use im_protocol::protocol::{
    peer, send_message_action, uk_update, ConversationKind, ConversationRef,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::server::{OnlineDeviceRegistry, ServerStorage};
use im_protocol::ProtocolResult;
use mp_infra::cache::{CacheClient, CacheConnection};
use std::collections::HashSet;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Weak,
};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

const QUEUE_CAPACITY: usize = 256;
const TYPING_QUEUE_CAPACITY: usize = 32;
const TYPING_LIFETIME: Duration = Duration::from_secs(3);
const REDIS_DEADLINE: Duration = Duration::from_secs(1);
const SUBSCRIBE_RETRY: Duration = Duration::from_secs(1);

/// Owns local delivery, Redis publication and Redis subscription tasks for one node.
pub struct RedisEnvelopeRelay {
    tasks: [JoinHandle<()>; 3],
    subscribed: Arc<AtomicBool>,
    presence: Arc<ClusterDevicePresence>,
    calls: Arc<RedisCallRelay>,
    typing: mpsc::Sender<TypingDelivery>,
}

impl RedisEnvelopeRelay {
    /// Reports whether the node is currently subscribed to peer notifications.
    pub fn is_subscribed(&self) -> bool {
        self.subscribed.load(Ordering::Relaxed)
    }

    /// Shares the cluster device view with profile reads and offline delivery workers.
    pub fn device_presence(&self) -> Arc<ClusterDevicePresence> {
        Arc::clone(&self.presence)
    }

    /// Connects call RPCs to the same node identity, publisher and subscription.
    pub fn call_relay(&self) -> Arc<dyn P2pCallRelay> {
        self.calls.clone()
    }

    /// Queues one typing pulse and its entire audience without awaiting a gateway lock.
    pub fn typing_handler(&self, pool: PgPool) -> Box<dyn RpcHandler> {
        let queue = self.typing.clone();
        Box::new(PostgresTypingHandler::new(
            pool,
            move |notifications: Vec<PushNotification>| {
                let Some(first) = notifications.first() else {
                    return;
                };
                let app_id = first.app_id;
                let event = TypingDelivery {
                    notifications: notifications.into(),
                    expires_at: Instant::now() + TYPING_LIFETIME,
                };
                if queue.try_send(event).is_err() {
                    tracing::debug!(app_id, "realtime typing queue unavailable");
                }
            },
        ))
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

/// Reads the socket registry directly because profile dispatch already holds a server read guard.
struct GatewayDevicePresence(Weak<OnlineDeviceRegistry>);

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
impl LocalDevicePresence for GatewayDevicePresence {
    /// Reads app-scoped update connections from the live gateway.
    async fn devices(&self, app_id: i64, user_id: i64) -> Result<HashSet<i64>, &'static str> {
        let registry = self
            .0
            .upgrade()
            .ok_or("local IM device registry unavailable")?;
        Ok(online_update_device_ids(&registry, app_id, user_id))
    }
}

enum PeerPublication {
    AccountPts(Box<UpdateMessage>),
    Typing(TypingDelivery),
    Presence(PresenceEvent),
    Call(CallRelayEvent),
}

#[derive(Clone)]
struct TypingDelivery {
    notifications: Arc<[PushNotification]>,
    expires_at: Instant,
}

/// Keeps a room-wide pulse in one Redis queue slot and one publication.
#[derive(serde::Serialize, serde::Deserialize)]
struct ClusterTypingBatch {
    origin: u64,
    typing_notifications: Vec<WirePushNotification>,
}

enum PeerDelivery {
    AccountPts(UpdateMessage),
    AccountState(UpdateMessage),
    Typing(UpdateMessage, Option<i64>),
}

/// Reuses both wire variants emitted by compatibility nodes.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum PeerEvent {
    Push(ClusterPush),
    TypingBatch(ClusterTypingBatch),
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
        let mut gateway = self.with_postgres_envelope(pool, config, check_quota, move |message| {
            observe(message);
            sender.try_send(message.clone()).map_err(|_| {
                UpdatesStorageError::Unavailable("IM envelope delivery queue unavailable".into())
            })
        });
        let online_registry = Arc::downgrade(gateway.server.get_mut().online_registry());
        let gateway = Arc::new(gateway);
        let (peer, peer_pending) = mpsc::channel(QUEUE_CAPACITY);
        let (typing, pending_typing) = mpsc::channel(TYPING_QUEUE_CAPACITY);
        let presence = Arc::new(ClusterDevicePresence::new(
            node_id,
            Arc::new(GatewayDevicePresence(online_registry)),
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
                tokio::spawn(deliver_local(
                    Arc::downgrade(&gateway),
                    pending,
                    pending_typing,
                    peer,
                )),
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
            typing,
        };
        (gateway, relay)
    }
}

/// Sends locally without waiting on Redis. A saturated peer queue leaves PostgreSQL as the source for catch-up.
async fn deliver_local<S: ServerStorage + 'static>(
    gateway: Weak<Wire2WebSocketGateway<S>>,
    mut pending: mpsc::Receiver<UpdateMessage>,
    mut pending_typing: mpsc::Receiver<TypingDelivery>,
    peer: mpsc::Sender<PeerPublication>,
) {
    loop {
        tokio::select! {
            biased;
            Some(message) = pending.recv() => {
                let Some(gateway) = gateway.upgrade() else { return; };
                let app_id = message.app_id;
                if peer.try_send(PeerPublication::AccountPts(Box::new(message.clone()))).is_err() {
                    tracing::debug!(app_id, "IM Redis peer queue unavailable");
                }
                if gateway.deliver_committed_pts(message).await.is_err() {
                    tracing::warn!(app_id, "IM local envelope delivery failed");
                }
            }
            Some(typing) = pending_typing.recv() => {
                if typing.expires_at <= Instant::now() { continue; }
                let Some(gateway) = gateway.upgrade() else { return; };
                // Leave room for committed updates and control events in the shared peer queue.
                if peer.capacity() > QUEUE_CAPACITY / 2 {
                    let _ = peer.try_send(PeerPublication::Typing(typing.clone()));
                }
                for notification in &*typing.notifications {
                    if typing.expires_at <= Instant::now() { break; }
                    if let Some(message) = &notification.update_message {
                        deliver_typing(&gateway, message.clone(), None).await;
                    }
                }
            }
            else => return,
        }
    }
}

/// Sends a zero-SEQ typing packet only to this gateway's eligible application connections.
async fn deliver_typing<S: ServerStorage + 'static>(
    gateway: &Wire2WebSocketGateway<S>,
    message: UpdateMessage,
    excluded_device_id: Option<i64>,
) {
    let packet = build_updates_packet(vec![message.update], chrono::Utc::now().timestamp(), 0);
    let delivered = gateway
        .message_server()
        .read()
        .await
        .broadcast_update_to_user_for_app_except_device(
            message.user_id,
            message.app_id,
            excluded_device_id,
            packet,
        )
        .await;
    tracing::debug!(
        app_id = message.app_id,
        count = delivered.unwrap_or(0),
        "delivered realtime typing"
    );
}

/// Keeps durable account-state positions inside StateEntry, independently of account message PTS.
fn committed_peer_event(node_id: u64, message: &UpdateMessage) -> ClusterPush {
    if matches!(
        message.update.kind.as_ref(),
        Some(uk_update::Kind::UpdateState(_))
    ) {
        ClusterPush {
            origin: node_id,
            nats_group: None,
            notification: WirePushNotification::from_domain(&PushNotification {
                app_id: message.app_id,
                user_id: message.user_id,
                device_ids: Vec::new(),
                push_type: PushType::Realtime,
                update_message: Some(message.clone()),
                seq: None,
            }),
        }
    } else {
        ClusterPush::committed_pts(node_id, message)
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
                serde_json::to_vec(&committed_peer_event(node_id, &message)),
            ),
            PeerPublication::Typing(typing) => {
                if typing.expires_at <= Instant::now() {
                    continue;
                }
                let notifications = &*typing.notifications;
                let Some(first) = notifications.first() else {
                    continue;
                };
                let payload = if notifications.len() == 1 {
                    serde_json::to_vec(&ClusterPush {
                        origin: node_id,
                        nats_group: None,
                        notification: WirePushNotification::from_domain(first),
                    })
                } else {
                    serde_json::to_vec(&ClusterTypingBatch {
                        origin: node_id,
                        typing_notifications: notifications
                            .iter()
                            .map(WirePushNotification::from_domain)
                            .collect(),
                    })
                };
                (Some(first.app_id), payload)
            }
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

/// Accepts scoped committed PTS, account state and online-only typing from other Redis nodes.
fn peer_update(event: ClusterPush, node_id: u64) -> Option<PeerDelivery> {
    if event.origin == node_id || event.nats_group.is_some() {
        return None;
    }
    let notification = event.notification.to_domain().ok()?;
    let message = notification.update_message?;
    if notification.app_id != message.app_id
        || notification.user_id != message.user_id
        || message.app_id <= 0
        || message.user_id <= 0
        || message.channel_id.is_some()
        || message.target_device_id.is_some()
    {
        return None;
    }
    if notification.push_type.is_realtime() {
        if notification.device_ids != [0] && !notification.device_ids.is_empty() {
            return None;
        }
        let unpositioned = notification.seq.is_none()
            && message.device_id == 0
            && message.pts == 0
            && message.qts == 0
            && message.seq == 0
            && message.pts_count == 0
            && message.qts_count == 0
            && message.account_seq.is_none()
            && message.delivery_seq.is_none();
        if !unpositioned {
            return None;
        }
        if let Some(uk_update::Kind::UpdateState(state)) = message.update.kind.as_ref() {
            let entry = state.entry.as_ref()?;
            if entry.seq <= 0
                || entry.rev < 0
                || !(1..=200).contains(&entry.entity_key.chars().count())
                || entry.entity_key.contains('\0')
                || entry.data.as_ref().is_some_and(|data| data.len() > 65536)
                || (entry.removed && entry.data.is_some())
            {
                return None;
            }
            return (notification.push_type == PushType::Realtime)
                .then_some(PeerDelivery::AccountState(message));
        }
        return valid_typing(&message).then_some(PeerDelivery::Typing(
            message,
            notification.push_type.realtime_excluded_device(),
        ));
    }
    if notification.push_type != PushType::PtsUpdate
        || !notification.device_ids.is_empty()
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
    matches_account_pts.then_some(PeerDelivery::AccountPts(message))
}

/// Accepts a direct typing update or an ordinary group actor bound to the update application.
fn valid_typing(message: &UpdateMessage) -> bool {
    match message.update.kind.as_ref() {
        Some(uk_update::Kind::UpdateUserTyping(typing)) => {
            typing.user_id > 0
                && typing.user_id != message.user_id
                && typing
                    .action
                    .as_ref()
                    .is_some_and(|action| action.kind.is_some())
        }
        Some(uk_update::Kind::UpdateChatUserTyping(typing)) => {
            let actor = typing.from_id.as_ref().and_then(|peer| peer.kind.as_ref());
            typing.chat_id > 0
                && matches!(actor, Some(peer::Kind::PeerUser(user))
                if user.user_id > 0 && user.user_id != message.user_id && user.app_id == Some(message.app_id))
                && matches!(
                    typing
                        .action
                        .as_ref()
                        .and_then(|action| action.kind.as_ref()),
                    Some(
                        send_message_action::Kind::SendMessageTypingAction(_)
                            | send_message_action::Kind::SendMessageCancelAction(_)
                    )
                )
        }
        _ => false,
    }
}

/// Verifies each recipient before delivering a transient batch to local authenticated sockets.
async fn receive_typing_batch<S: ServerStorage + 'static>(
    gateway: &Wire2WebSocketGateway<S>,
    node_id: u64,
    batch: ClusterTypingBatch,
) {
    if batch.origin == node_id || batch.typing_notifications.len() > MAX_GROUP_TYPING_RECIPIENTS {
        return;
    }
    for notification in batch.typing_notifications {
        if let Some(PeerDelivery::Typing(message, excluded)) = peer_update(
            ClusterPush {
                origin: batch.origin,
                nats_group: None,
                notification,
            },
            node_id,
        ) {
            deliver_typing(gateway, message, excluded).await;
        }
    }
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
                    PeerEvent::TypingBatch(event) => {
                        let Some(gateway) = gateway.upgrade() else {
                            return;
                        };
                        receive_typing_batch(&gateway, node_id, event).await;
                        continue;
                    }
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
                let message = match message {
                    PeerDelivery::AccountPts(message) | PeerDelivery::AccountState(message) => {
                        message
                    }
                    PeerDelivery::Typing(message, excluded_device_id) => {
                        deliver_typing(&gateway, message, excluded_device_id).await;
                        continue;
                    }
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

#[cfg(test)]
mod state_tests {
    use super::*;
    use crate::protocol::typing::group_typing_update;
    use crate::updates::computation::realtime_push::build_realtime_push_notification;
    use crate::updates::{types::UpdatesEvent, write::committed::committed_account_state_event};
    use im_protocol::protocol::{SendMessageAction, SendMessageTypingActionCtor, StateEntry};

    /// Rejects a peer's group pulse if it claims an actor from another application or echoes to that actor.
    #[test]
    fn should_scope_peer_group_typing_to_the_recipient_application() {
        let app = 27;
        let actor = 9007199254740993;
        let recipient = 9007199254740994;
        let room = 9007199254741099;
        let event =
            |actor_app, recipient_id| {
                let action = SendMessageAction {
                    kind: Some(send_message_action::Kind::SendMessageTypingAction(
                        SendMessageTypingActionCtor {},
                    )),
                };
                let update = group_typing_update(actor_app, actor, room, action);
                ClusterPush {
                    origin: 1,
                    nats_group: None,
                    notification: WirePushNotification::from_domain(
                        &build_realtime_push_notification(app, recipient_id, 0, update),
                    ),
                }
            };

        assert!(matches!(
            peer_update(event(app, recipient), 2),
            Some(PeerDelivery::Typing(_, None))
        ));
        assert!(peer_update(event(app + 1, recipient), 2).is_none());
        assert!(peer_update(event(app, actor), 2).is_none());
        assert!(peer_update(event(app, recipient), 1).is_none());
    }

    /// The publisher selects a state notification rather than mislabelling a zero-PTS entry.
    #[test]
    fn should_encode_committed_peer_state_for_roundtrip_delivery_without_allocating_message_positions(
    ) {
        // given
        let entry = StateEntry {
            seq: 9007199254740993,
            entity_key: "chat:42".into(),
            removed: false,
            data: Some(vec![42]),
            rev: 1,
        };
        let source = state_event(entry.clone())
            .notification
            .to_domain()
            .unwrap()
            .update_message
            .unwrap();
        // when
        let encoded = serde_json::to_vec(&committed_peer_event(101, &source)).unwrap();
        let decoded: ClusterPush = serde_json::from_slice(&encoded).unwrap();
        // then
        assert_eq!(decoded.origin, 101);
        assert!(decoded.nats_group.is_none());
        let notification = decoded.notification.clone().to_domain().unwrap();
        assert_eq!(notification.push_type, PushType::Realtime);
        assert_eq!(notification.seq, None);
        assert!(notification.device_ids.is_empty());
        let Some(PeerDelivery::AccountState(message)) = peer_update(decoded, 102) else {
            panic!("state publisher must produce an admissible peer state");
        };
        assert_eq!(message.update, source.update);
        assert_eq!((message.pts, message.qts, message.seq), (0, 0, 0));
        assert_eq!((message.account_seq, message.delivery_seq), (None, None));
    }

    /// Encodes the same notification envelope as the existing committed-state writer.
    fn state_event(entry: StateEntry) -> ClusterPush {
        let UpdatesEvent::PushNotification(notification) =
            committed_account_state_event(901, 9007199254740994, entry)
        else {
            panic!("committed state notification required");
        };
        ClusterPush {
            origin: 101,
            nats_group: None,
            notification: WirePushNotification::from_domain(&notification),
        }
    }

    /// Redis state admission retains the persisted state's structural and size constraints.
    #[test]
    fn should_reject_peer_account_states_that_cannot_be_persisted_as_valid_state_entries() {
        // given
        let valid = StateEntry {
            seq: 1,
            entity_key: "chat:42".into(),
            removed: false,
            data: None,
            rev: 0,
        };
        let cases = [
            (
                "zero position",
                StateEntry {
                    seq: 0,
                    ..valid.clone()
                },
            ),
            (
                "negative position",
                StateEntry {
                    seq: -1,
                    ..valid.clone()
                },
            ),
            (
                "empty key",
                StateEntry {
                    entity_key: String::new(),
                    ..valid.clone()
                },
            ),
            (
                "long Unicode key",
                StateEntry {
                    entity_key: "群".repeat(201),
                    ..valid.clone()
                },
            ),
            (
                "NUL key",
                StateEntry {
                    entity_key: "chat:\0".into(),
                    ..valid.clone()
                },
            ),
            (
                "negative revision",
                StateEntry {
                    rev: -1,
                    ..valid.clone()
                },
            ),
            (
                "oversize data",
                StateEntry {
                    data: Some(vec![0; 65537]),
                    ..valid.clone()
                },
            ),
            (
                "tombstone data",
                StateEntry {
                    removed: true,
                    data: Some(vec![]),
                    ..valid
                },
            ),
        ];
        // when / then
        for (reason, entry) in cases {
            assert!(
                matches!(peer_update(state_event(entry), 102), None),
                "{reason} must be rejected"
            );
        }
    }

    /// Accepts a full-width state position independently of all message and container counters.
    #[test]
    fn should_deliver_a_peer_account_state_without_treating_its_seq_as_message_pts() {
        // given
        let entry = StateEntry {
            seq: 9007199254740993,
            entity_key: "chat:9007199254740995".into(),
            removed: false,
            data: Some(vec![1, 2, 3]),
            rev: 1,
        };
        let UpdatesEvent::PushNotification(notification) =
            committed_account_state_event(901, 9007199254740994, entry.clone())
        else {
            panic!("committed state notification required");
        };
        let event = ClusterPush {
            origin: 101,
            nats_group: None,
            notification: WirePushNotification::from_domain(&notification),
        };
        // when
        let delivered = peer_update(event, 102);
        // then
        let Some(PeerDelivery::AccountState(message)) = delivered else {
            panic!("a committed peer account state must reach the online state path");
        };
        assert_eq!((message.app_id, message.user_id), (901, 9007199254740994));
        assert_eq!((message.pts, message.qts, message.seq), (0, 0, 0));
        assert_eq!((message.pts_count, message.qts_count), (0, 0));
        assert_eq!((message.account_seq, message.delivery_seq), (None, None));
        let Some(uk_update::Kind::UpdateState(state)) = message.update.kind else {
            panic!("account state entry required");
        };
        assert_eq!(state.entry, Some(entry));
    }
}
