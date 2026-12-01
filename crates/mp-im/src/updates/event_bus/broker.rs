//! Updates partitioning and receive policy over a caller-provided broker subscription.

use std::fmt::Display;
use std::future::Future;
use std::time::{Duration, Instant};

use futures_util::{Stream, StreamExt};

use super::batch::PendingUpdatesBatch;
use crate::updates::types::{
    decode_event_msgpack, encode_event_msgpack, UpdatePartitionKey, UpdatesEvent,
    UpdatesStorageError,
};

/// Serialized event content and routing key for a broker adapter.
pub struct EncodedBrokerEvent {
    /// MessagePack body in the Updates wire format.
    pub payload: Vec<u8>,
    /// Existing binary form of the optional partition string.
    pub partition_key: Option<Vec<u8>>,
}

/// Encodes an event with its existing broker partition key.
pub fn encode_broker_event(
    event: &UpdatesEvent,
) -> Result<EncodedBrokerEvent, UpdatesStorageError> {
    Ok(EncodedBrokerEvent {
        payload: encode_event_msgpack(event)?,
        partition_key: event_partition(event).map(|key| key.to_db_key().into_bytes()),
    })
}

/// Queues an ordinary publish on an active runtime or returns its result to a synchronous caller.
pub fn publish_best_effort(
    publish: impl Future<Output = Result<(), UpdatesStorageError>> + Send + 'static,
) -> Result<(), UpdatesStorageError> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            if let Err(error) = publish.await {
                log::warn!("MQ event publish failed: {error}");
            }
        });
        return Ok(());
    }

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            UpdatesStorageError::Unavailable(format!("build runtime failed: {error}"))
        })?
        .block_on(publish)
}

/// Supplies a broker delivery and its acknowledgement without exposing the broker implementation.
pub trait BrokerDelivery: Send {
    type Error: Display;

    /// The MessagePack bytes of the Updates event.
    fn payload(&self) -> &[u8];

    /// The full broker message size used for receive metrics.
    fn size_bytes(&self) -> u64;

    /// Acknowledge this individual delivery at the caller's chosen processing boundary.
    fn acknowledge(self) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Decoded events and whether the caller must replace the underlying subscription.
pub struct BrokerBatch {
    pub events: Vec<UpdatesEvent>,
    pub stream_ended: bool,
}

/// Decoded events with receipts that have not been acknowledged.
pub struct PendingBrokerBatch {
    pub batch: PendingUpdatesBatch,
    pub stream_ended: bool,
}

/// Select the existing broker partition for an event with a user, device or channel scope.
pub fn event_partition(event: &UpdatesEvent) -> Option<UpdatePartitionKey> {
    match event {
        UpdatesEvent::WritePts(message) => Some(UpdatePartitionKey::User {
            app_id: message.app_id,
            user_id: message.user_id,
        }),
        UpdatesEvent::WriteQts(message) => Some(UpdatePartitionKey::Device {
            app_id: message.app_id,
            user_id: message.user_id,
            device_id: message.device_id,
        }),
        UpdatesEvent::WriteChannel(message) => {
            message
                .channel_id
                .map(|channel_id| UpdatePartitionKey::Channel {
                    app_id: message.app_id,
                    channel_id,
                })
        }
        UpdatesEvent::WriteDeviceSeqUpdate {
            app_id,
            user_id,
            device_id,
            ..
        } => Some(UpdatePartitionKey::Device {
            app_id: *app_id,
            user_id: *user_id,
            device_id: *device_id,
        }),
        UpdatesEvent::QtsConfirmed {
            app_id, user_id, ..
        }
        | UpdatesEvent::DeviceOnline {
            app_id, user_id, ..
        }
        | UpdatesEvent::DeviceOffline {
            app_id, user_id, ..
        }
        | UpdatesEvent::DeviceLogout {
            app_id, user_id, ..
        }
        | UpdatesEvent::AdminDisconnectUserConnections {
            app_id, user_id, ..
        }
        | UpdatesEvent::AuthorizationSessionRevoked {
            app_id, user_id, ..
        }
        | UpdatesEvent::AuthorizationPolicyChanged {
            app_id, user_id, ..
        } => Some(UpdatePartitionKey::User {
            app_id: *app_id,
            user_id: *user_id,
        }),
        // Moderation events have no user recipient. They remain ordered by
        // their durable outbox lease rather than a synthetic user key.
        UpdatesEvent::ModerationReportCreated { .. } => None,
        UpdatesEvent::PushNotification(notification)
        | UpdatesEvent::TracedPushNotification { notification, .. } => {
            Some(UpdatePartitionKey::User {
                app_id: notification.app_id,
                user_id: notification.user_id,
            })
        }
    }
}

/// Read and acknowledge one batch, leaving a live subscription available after idle timeout.
pub async fn poll_broker_batch<D: BrokerDelivery + 'static>(
    stream: &mut (impl Stream<Item = Result<D, D::Error>> + Unpin),
    limit: usize,
    observe: impl FnMut(&str, u64, u64),
) -> BrokerBatch {
    let PendingBrokerBatch {
        batch,
        stream_ended,
    } = poll_pending_broker_batch(stream, limit, observe).await;
    BrokerBatch {
        events: batch.acknowledge_all().await,
        stream_ended,
    }
}

/// Polls valid deliveries without signalling successful processing to the broker.
/// Malformed frames are discarded and acknowledged as before.
pub async fn poll_pending_broker_batch<D: BrokerDelivery + 'static>(
    stream: &mut (impl Stream<Item = Result<D, D::Error>> + Unpin),
    limit: usize,
    mut observe: impl FnMut(&str, u64, u64),
) -> PendingBrokerBatch {
    let mut batch = PendingBrokerBatch {
        batch: PendingUpdatesBatch::from_events(Vec::with_capacity(limit)),
        stream_ended: false,
    };
    while batch.batch.event_count() < limit {
        let started_at = Instant::now();
        match tokio::time::timeout(Duration::from_millis(100), stream.next()).await {
            Ok(Some(Ok(delivery))) => {
                let duration_us = elapsed_us(started_at);
                let bytes = delivery.size_bytes();
                match decode_event_msgpack(delivery.payload()) {
                    Ok(event) => {
                        observe("ok", duration_us, bytes);
                        batch.batch.push_delivery(
                            event,
                            Box::pin(async move {
                                delivery.acknowledge().await.map_err(|error| {
                                    UpdatesStorageError::Unavailable(error.to_string())
                                })
                            }),
                        );
                    }
                    Err(error) => {
                        observe("error", duration_us, bytes);
                        log::warn!("MQ consumer decode error: {error}, skipping message");
                        if let Err(error) = delivery.acknowledge().await {
                            log::warn!("MQ consumer ack error after decode failure: {error}");
                            break;
                        }
                    }
                }
            }
            Ok(Some(Err(error))) => {
                observe("error", elapsed_us(started_at), 0);
                log::warn!("MQ consumer receive error: {error}, stopping batch");
                break;
            }
            Ok(None) => {
                batch.stream_ended = true;
                break;
            }
            Err(_) => break,
        }
    }
    batch
}

/// Compute metric latency in microseconds without truncation on overflow.
fn elapsed_us(started_at: Instant) -> u64 {
    started_at.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}
