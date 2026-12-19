//! Trusted-host P2P operations on the same approved lease and worker as Wire2.

use std::{
    collections::HashMap,
    sync::{atomic::Ordering, Arc, Mutex},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use mp_sdk_core::p2p::{
    P2pClient, P2pConnection, P2pDelivery, P2pDiscoveredPeer, P2pMailboxBatch, P2pPeerEvent,
    P2pPeerId,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{sdk_error, RealKernel, State, Subscription, NEXT_SUBSCRIPTION};
use crate::{
    callbacks::{Completion, EventSink},
    error::FfiError,
};

const MAX_PAYLOAD: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 64;

/// Connection handles and the most recent mailbox pull from one bound app session.
#[derive(Default)]
pub(super) struct Resources {
    connections: HashMap<Uuid, Arc<P2pConnection>>,
    mailbox: Option<(Uuid, Arc<P2pMailboxBatch>)>,
}

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Open,
    Listen,
    Discover,
    Connect {
        peer: Peer,
    },
    Send {
        connection_id: Uuid,
        encrypted_payload_b64: String,
    },
    Release {
        connection_id: Uuid,
    },
    Receive,
    MailboxSync {
        limit: Option<u16>,
    },
    MailboxAck {
        batch_id: Uuid,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    app_id: String,
    account_id: String,
    device_id: String,
    endpoint_id: String,
}

impl Peer {
    /// Reads textual i64 coordinates losslessly across the N-API JSON boundary.
    fn into_core(self) -> Result<P2pPeerId, FfiError> {
        if self.endpoint_id.is_empty() || self.endpoint_id.len() > 128 {
            return Err(FfiError::invalid_params(&["peer.endpoint_id"]));
        }
        Ok(P2pPeerId::new(
            coordinate(&self.app_id, "peer.app_id")?,
            coordinate(&self.account_id, "peer.account_id")?,
            coordinate(&self.device_id, "peer.device_id")?,
            self.endpoint_id,
        ))
    }
}

/// Rejects noncanonical, nonpositive or out-of-range peer coordinates.
fn coordinate(text: &str, field: &str) -> Result<i64, FfiError> {
    text.parse::<i64>()
        .ok()
        .filter(|value| *value > 0 && value.to_string() == text)
        .ok_or_else(|| FfiError::invalid_params(&[field]))
}

/// Decodes one bounded, canonical standard Base64 ciphertext.
fn payload(encoded: &str) -> Result<Vec<u8>, FfiError> {
    let invalid = || FfiError::invalid_params(&["encrypted_payload_b64"]);
    if encoded.is_empty() || encoded.len() > 4 * MAX_PAYLOAD.div_ceil(3) {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    if bytes.is_empty() || bytes.len() > MAX_PAYLOAD {
        return Err(invalid());
    }
    Ok(bytes)
}

impl State {
    /// Checks the live handle and allows a short, synchronous access to its retained resources.
    fn p2p_resources<T>(
        &self,
        id: &str,
        work: impl FnOnce(P2pClient, &mut Resources) -> Result<T, FfiError>,
    ) -> Result<T, FfiError> {
        let mut sessions = self
            .app_sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let bound = sessions.get_mut(id).ok_or_else(FfiError::not_initialized)?;
        let client = bound.app.p2p().map_err(sdk_error)?;
        work(client, &mut bound.p2p)
    }
}

impl RealKernel {
    /// Schedules a host command on the instance-owned pinned protocol worker.
    pub(super) fn invoke_p2p(&self, id: String, request: String, done: Completion) {
        let state = self.state.clone();
        self.protocol_worker().spawn_pinned(move || async move {
            let result = tokio::select! {
                biased;
                () = state.stopped.cancelled() => Err(FfiError::not_initialized()),
                result = execute(&state, &id, &request) => result,
            };
            match result {
                Ok(value) => done.resolve(&value.to_string()),
                Err(error) => done.reject_err(&error),
            }
        });
    }

    /// Publishes directory transitions only while this subscription and app lease remain live.
    pub(super) fn subscribe_p2p(&self, session_id: &str, sink: EventSink) -> Result<u64, FfiError> {
        let mut events = self
            .state
            .p2p_resources(session_id, |client, _| client.on_peer().map_err(sdk_error))?;
        let mut subscriptions = self
            .state
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.state.stopped.is_cancelled() {
            return Err(FfiError::not_initialized());
        }
        let id = NEXT_SUBSCRIPTION.fetch_add(1, Ordering::Relaxed);
        let subscription = Arc::new(Subscription {
            sink: Mutex::new(Some(sink)),
            cancelled: CancellationToken::new(),
            cancel_stream: Box::new(|| {}),
        });
        subscriptions.insert(id, subscription.clone());
        let state = self.state.clone();
        self.protocol_worker().spawn_pinned(move || async move {
            loop {
                let event = tokio::select! {
                    biased;
                    () = subscription.cancelled.cancelled() => break,
                    event = events.next() => event,
                };
                let (kind, peer) = match event {
                    Ok(P2pPeerEvent::Found(peer)) => ("found", peer),
                    Ok(P2pPeerEvent::Lost(peer)) => ("lost", peer),
                    Err(error) => {
                        subscription.deliver(
                            id,
                            &json!({ "kind": "closed", "code": error.error_code() }).to_string(),
                        );
                        break;
                    }
                };
                subscription.deliver(
                    id,
                    &json!({ "kind": kind, "peer": discovered_peer(peer) }).to_string(),
                );
            }
            state
                .subscriptions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&id);
        });
        Ok(id)
    }
}

/// Executes one operation using authority resolved from the existing bound app.
async fn execute(state: &State, id: &str, request: &str) -> Result<Value, FfiError> {
    let request = serde_json::from_str(request)
        .map_err(|_| FfiError::invalid_with_reason("invalid_p2p_request"))?;
    let client = state.p2p_resources(id, |client, _| Ok(client))?;
    match request {
        Request::Open => Ok(json!({})),
        Request::Listen => Ok(peer_json(&client.listen().await.map_err(sdk_error)?)),
        Request::Discover => Ok(Value::Array(
            client
                .discover()
                .await
                .map_err(sdk_error)?
                .into_iter()
                .map(discovered_peer)
                .collect(),
        )),
        Request::Connect { peer } => {
            let connection = client
                .connect(&peer.into_core()?)
                .await
                .map_err(sdk_error)?;
            state.p2p_resources(id, |_, resources| {
                if resources.connections.len() >= MAX_CONNECTIONS {
                    return Err(FfiError::invalid_with_reason("too_many_p2p_connections"));
                }
                let connection_id = Uuid::new_v4();
                resources
                    .connections
                    .insert(connection_id, Arc::new(connection));
                Ok(json!({ "connection_id": connection_id }))
            })
        }
        Request::Send {
            connection_id,
            encrypted_payload_b64,
        } => {
            let connection = state.p2p_resources(id, |_, resources| {
                resources
                    .connections
                    .get(&connection_id)
                    .cloned()
                    .ok_or_else(FfiError::not_initialized)
            })?;
            let receipt = connection
                .send(payload(&encrypted_payload_b64)?)
                .await
                .map_err(sdk_error)?;
            let delivery = match receipt.delivery {
                P2pDelivery::Sent => "sent",
                P2pDelivery::Queued => "queued",
            };
            Ok(json!({ "trace_id": receipt.trace_id, "delivery": delivery }))
        }
        Request::Release { connection_id } => state.p2p_resources(id, |_, resources| {
            resources.connections.remove(&connection_id);
            Ok(json!({}))
        }),
        Request::Receive => {
            let messages = client.receive().await.map_err(sdk_error)?;
            Ok(Value::Array(
                messages
                    .into_iter()
                    .map(|message| {
                        json!({
                            "trace_id": message.trace_id, "endpoint_id": message.endpoint_id,
                            "user_ref": message.user_ref, "device_key_ref": message.device_key_ref,
                            "encrypted_payload_b64": STANDARD.encode(message.encrypted_payload),
                        })
                    })
                    .collect(),
            ))
        }
        Request::MailboxSync { limit } => {
            let batch = client.mailbox_sync(limit).await.map_err(sdk_error)?;
            state.p2p_resources(id, |_, resources| {
                let batch_id = Uuid::new_v4();
                let items: Vec<_> = batch.items().iter().map(|item| json!({
                    "item_id": item.item_id, "trace_id": item.trace_id, "payload_type": item.payload_type,
                    "sender_account_id": item.sender_account_id.to_string(), "sender_device_id": item.sender_device_id.to_string(),
                    "encrypted_payload_b64": STANDARD.encode(&item.encrypted_payload),
                    "encrypted_file_refs": item.encrypted_file_refs, "created_at": item.created_at.to_string(),
                    "expires_at": item.expires_at.to_string(),
                })).collect();
                resources.mailbox = Some((batch_id, Arc::new(batch)));
                Ok(json!({ "batch_id": batch_id, "items": items }))
            })
        }
        Request::MailboxAck { batch_id } => {
            let batch = state.p2p_resources(id, |_, resources| {
                resources
                    .mailbox
                    .as_ref()
                    .filter(|(id, _)| *id == batch_id)
                    .map(|(_, batch)| batch.clone())
                    .ok_or_else(FfiError::not_initialized)
            })?;
            let ack = batch.acknowledge().await.map_err(sdk_error)?;
            state.p2p_resources(id, |_, resources| {
                if matches!(resources.mailbox, Some((id, _)) if id == batch_id) {
                    resources.mailbox = None;
                }
                Ok(json!({ "deleted_item_ids": ack.deleted_item_ids, "missing_item_ids": ack.missing_item_ids }))
            })
        }
    }
}

/// Projects the peer's scope with exact i64 textual coordinates.
fn peer_json(id: &P2pPeerId) -> Value {
    json!({
        "app_id": id.app_id.to_string(), "account_id": id.account_id.to_string(),
        "device_id": id.device_id.to_string(), "endpoint_id": id.endpoint_id,
    })
}

/// Preserves directory metadata without trusting any host-provided display values.
fn discovered_peer(peer: P2pDiscoveredPeer) -> Value {
    json!({ "id": peer_json(&peer.id), "display_name": peer.display_name, "same_user": peer.same_user })
}
