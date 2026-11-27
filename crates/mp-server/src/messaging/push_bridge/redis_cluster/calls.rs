//! Device-scoped P2P signaling over the authenticated IM cluster cache.

use std::{collections::HashMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine};
use im_protocol::protocol::{uk_update, UkUpdate};
use parking_lot::Mutex;
use prost::Message;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use super::{Outgoing, RedisClusterPushBridge};
use crate::p2p::call::P2pCallRelay;

const REPLY_TIMEOUT_MS: i64 = 700;

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct CallDestination {
    app_id: i64,
    account_id: i64,
    device_id: i64,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "call_relay")]
pub(super) enum CallRelayEvent {
    Request {
        id: Uuid,
        origin: u64,
        destination: CallDestination,
        deadline_ms: i64,
        update: Option<String>,
    },
    Received {
        id: Uuid,
        origin: u64,
    },
}

/// Shares positive delivery replies between the requesting handler and cluster subscriber.
pub(super) struct CallRelayState {
    local: Arc<dyn P2pCallRelay>,
    replies: Mutex<HashMap<Uuid, oneshot::Sender<()>>>,
}

/// Clears the reply slot when a request completes, times out or is cancelled.
struct PendingCallReply<'a> {
    id: Uuid,
    state: &'a CallRelayState,
}

impl Drop for PendingCallReply<'_> {
    fn drop(&mut self) {
        self.state.replies.lock().remove(&self.id);
    }
}

impl CallRelayState {
    /// Starts with the local-only authenticated socket relay.
    pub(super) fn new(local: Arc<dyn P2pCallRelay>) -> Self {
        Self {
            local,
            replies: Mutex::new(HashMap::new()),
        }
    }

    /// Responds only after matching an eligible local connection or enqueueing its update.
    pub(super) async fn receive(
        &self,
        node_id: u64,
        event: CallRelayEvent,
        publish: &mpsc::Sender<Outgoing>,
    ) {
        match event {
            CallRelayEvent::Received { id, origin } if origin == node_id => {
                if let Some(reply) = self.replies.lock().remove(&id) {
                    let _ = reply.send(());
                }
            }
            CallRelayEvent::Request {
                id,
                origin,
                destination,
                deadline_ms,
                update,
            } if origin != node_id => {
                let remaining = deadline_ms.saturating_sub(now_ms());
                if !(1..=REPLY_TIMEOUT_MS * 2).contains(&remaining) {
                    return;
                }
                let response = tokio::time::timeout(
                    Duration::from_millis(remaining.min(REPLY_TIMEOUT_MS) as u64),
                    self.deliver(destination, deadline_ms, update),
                )
                .await;
                if matches!(response, Ok(true)) {
                    let _ = publish
                        .try_send(Outgoing::CallRelay(CallRelayEvent::Received { id, origin }));
                }
            }
            _ => {}
        }
    }

    /// Uses the same scope and socket readiness checks for probes and actual delivery.
    async fn deliver(
        &self,
        destination: CallDestination,
        deadline_ms: i64,
        update: Option<String>,
    ) -> bool {
        let CallDestination {
            app_id,
            account_id,
            device_id,
        } = destination;
        let Some(update) = update else {
            return self.local.is_online(app_id, account_id, device_id).await;
        };
        let Some(update) = decode_scoped_update(&update, destination) else {
            return false;
        };
        self.local
            .send(app_id, account_id, device_id, deadline_ms, update)
            .await
    }
}

impl RedisClusterPushBridge {
    /// Waits at most one bounded round trip for a peer to confirm the exact device.
    async fn request_call_delivery(
        &self,
        destination: CallDestination,
        expires_at: i64,
        update: Option<uk_update::Kind>,
    ) -> bool {
        let now = now_ms();
        let deadline_ms = expires_at.min(now.saturating_add(REPLY_TIMEOUT_MS));
        let remaining = deadline_ms.saturating_sub(now);
        if remaining <= 0 {
            return false;
        }
        let id = Uuid::now_v7();
        let (reply, wait) = oneshot::channel();
        self.calls.replies.lock().insert(id, reply);
        let _pending = PendingCallReply {
            id,
            state: &self.calls,
        };
        let update =
            update.map(|kind| STANDARD.encode(UkUpdate { kind: Some(kind) }.encode_to_vec()));
        if self
            .publish
            .try_send(Outgoing::CallRelay(CallRelayEvent::Request {
                id,
                origin: self.node_id,
                destination,
                deadline_ms,
                update,
            }))
            .is_err()
        {
            return false;
        }
        matches!(
            tokio::time::timeout(Duration::from_millis(remaining as u64), wait).await,
            Ok(Ok(()))
        )
    }
}

#[async_trait]
impl P2pCallRelay for RedisClusterPushBridge {
    /// Looks for a live recipient without requiring all other cluster members to respond.
    async fn is_online(&self, app_id: i64, account_id: i64, device_id: i64) -> bool {
        self.calls
            .local
            .is_online(app_id, account_id, device_id)
            .await
            || self
                .request_call_delivery(
                    CallDestination {
                        app_id,
                        account_id,
                        device_id,
                    },
                    i64::MAX,
                    None,
                )
                .await
    }

    /// Delivers locally or requests enqueue confirmation from a peer before reporting success.
    async fn send(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        expires_at: i64,
        update: uk_update::Kind,
    ) -> bool {
        self.calls
            .local
            .send(app_id, account_id, device_id, expires_at, update.clone())
            .await
            || self
                .request_call_delivery(
                    CallDestination {
                        app_id,
                        account_id,
                        device_id,
                    },
                    expires_at,
                    Some(update),
                )
                .await
    }
}

/// Checks the encoded event against the routing tuple before using the socket transport.
fn decode_scoped_update(encoded: &str, destination: CallDestination) -> Option<uk_update::Kind> {
    let bytes = STANDARD.decode(encoded).ok()?;
    let update = UkUpdate::decode(bytes.as_slice()).ok()?.kind?;
    let matches = match &update {
        uk_update::Kind::UpdateP2pCallSignal(event) => {
            event.signal.as_ref().is_some_and(|signal| {
                (
                    signal.app_id,
                    signal.target_account_id,
                    signal.target_device_id,
                ) == (
                    destination.app_id,
                    destination.account_id,
                    destination.device_id,
                )
            })
        }
        uk_update::Kind::UpdateP2pCallState(event) => {
            matches!(event.state.as_str(), "rejected" | "ended")
        }
        _ => false,
    };
    matches.then_some(update)
}

/// Issues and compares cluster relay deadlines in Unix milliseconds.
fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
