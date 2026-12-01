//! Connects Updates notifications to the generic MessageServer.

use std::{collections::HashSet, future::Future, ops::RangeInclusive, sync::Arc};

use async_trait::async_trait;
use im_protocol::error::ProtocolError;
use im_protocol::protocol::{uk_updates, UkUpdate, UkUpdates, UpdateShortCtor, UpdatesCtor};
use im_protocol::server::{MessageServer, ServerStorage};
use tokio::sync::RwLock;

use super::device_presence::{local_online_update_devices, LocalDevicePresence};
use crate::updates::computation::push_builder::build_updates_combined_packet;
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::{
    PushNotification, PushType, UpdateMessage, UpdatePartitionKey, UpdatesStorageError,
};

const DELIVERY_RECEIPT_WRITE_FAILED: &str = "DELIVERY_MSG_ID_REGISTER_FAILED";

/// Whether the local protocol server can answer presence for the whole account.
#[derive(Clone, Copy)]
pub enum PushPresenceCoverage {
    Local,
    Partial,
    ClusterRequired,
}

/// Persists one transport receipt for an app, user, device, message ID and delivery SEQ.
pub type DeliveryReceiptRegistrar =
    dyn Fn(i64, i64, i64, i64, i64) -> Result<(), UpdatesStorageError> + Send + Sync;

/// Persists the precise positions sent by one device frame.
pub type DeliveryRangeRegistrar = dyn Fn(i64, i64, i64, i64, RangeInclusive<i64>) -> Result<(), UpdatesStorageError>
    + Send
    + Sync;

/// Reads the pending suffix of a queued L1 batch scoped to one device.
pub type DeliveryBatchLoader = dyn Fn(UpdatePartitionKey, i64, i64) -> Result<Vec<UpdateMessage>, UpdatesStorageError>
    + Send
    + Sync;

/// Delivers packets through the protocol server's authenticated connection registry.
pub struct ProtocolPushBridge<S: ServerStorage> {
    message_server: Arc<RwLock<MessageServer<S>>>,
    normalize_app_id: fn(i64) -> i64,
    presence: PushPresenceCoverage,
    register_receipt: Option<Arc<DeliveryReceiptRegistrar>>,
    register_range: Option<Arc<DeliveryRangeRegistrar>>,
    load_delivery_batch: Option<Arc<DeliveryBatchLoader>>,
}

struct PushPacket {
    updates: UkUpdates,
    delivery_range: Option<RangeInclusive<i64>>,
}

impl<S: ServerStorage> ProtocolPushBridge<S> {
    /// Connects the shared bridge to an app resolver, presence policy and optional receipt store.
    pub fn new(
        message_server: Arc<RwLock<MessageServer<S>>>,
        normalize_app_id: fn(i64) -> i64,
        presence: PushPresenceCoverage,
        register_receipt: Option<Arc<DeliveryReceiptRegistrar>>,
    ) -> Self {
        Self {
            message_server,
            normalize_app_id,
            presence,
            register_receipt,
            register_range: None,
            load_delivery_batch: None,
        }
    }

    /// Adds a queue reader so one transport receipt can cover every update in a batch.
    pub fn with_delivery_batch_loader(mut self, loader: Arc<DeliveryBatchLoader>) -> Self {
        self.load_delivery_batch = Some(loader);
        self
    }

    /// Registers acknowledgements with their first and last positions.
    pub fn with_delivery_range_registrar(mut self, registrar: Arc<DeliveryRangeRegistrar>) -> Self {
        self.register_range = Some(registrar);
        self
    }

    /// Builds the complete packet, or skips an already acknowledged delivery batch.
    fn packet_for_push(
        &self,
        notification: &PushNotification,
        app_id: i64,
    ) -> Result<Option<PushPacket>, String> {
        let mut delivery_range = None;
        if notification.push_type == PushType::DeviceSeqUpdate {
            delivery_range = notification.seq.map(|last| last..=last);
        }
        let single_packet = || {
            Ok(Some(PushPacket {
                updates: build_push_updates(notification),
                delivery_range,
            }))
        };
        let (
            PushType::DeviceSeqUpdate,
            Some(
                first_row @ UpdateMessage {
                    delivery_seq: Some(first),
                    ..
                },
            ),
            Some(last),
        ) = (
            notification.push_type,
            notification.update_message.as_ref(),
            notification.seq,
        )
        else {
            return single_packet();
        };
        if *first <= 0 || last < *first {
            return Err("DEVICE_SEQ_BATCH_INVALID_RANGE".into());
        }
        if *first == last {
            return single_packet();
        }
        let [device_id] = notification.device_ids.as_slice() else {
            return Err("DEVICE_SEQ_BATCH_TARGET_REQUIRED".into());
        };
        if (first_row.app_id, first_row.user_id, first_row.device_id)
            != (app_id, notification.user_id, *device_id)
        {
            return Err("DEVICE_SEQ_BATCH_SCOPE_MISMATCH".into());
        }
        let load = self
            .load_delivery_batch
            .as_ref()
            .ok_or("DEVICE_SEQ_BATCH_LOADER_REQUIRED")?;
        let key = UpdatePartitionKey::Device {
            app_id,
            user_id: notification.user_id,
            device_id: *device_id,
        };
        let messages = load(key, *first, last)
            .map_err(|error| format!("DEVICE_SEQ_BATCH_READ_FAILED: {error}"))?;
        if messages.is_empty() {
            return Ok(None);
        }
        let first_sent = messages[0]
            .delivery_seq
            .ok_or("DEVICE_SEQ_BATCH_POSITION_REQUIRED")?;
        let updates = messages
            .into_iter()
            .map(|message| message.update)
            .filter(|update| update.kind.is_some())
            .collect();
        Ok(Some(PushPacket {
            updates: build_updates_combined_packet(updates, chrono::Utc::now().timestamp(), 0, 0),
            delivery_range: Some(first_sent..=last),
        }))
    }
}

#[async_trait]
impl<S: ServerStorage> LocalDevicePresence for ProtocolPushBridge<S> {
    /// Reports only this node's connections that are eligible for live updates.
    async fn devices(&self, app_id: i64, user_id: i64) -> Result<HashSet<i64>, &'static str> {
        let normalized = (self.normalize_app_id)(app_id);
        let devices = local_online_update_devices(&self.message_server, normalized, user_id).await;
        tracing::debug!(
            app_id = normalized,
            online_devices = devices.len(),
            "checked IM device presence"
        );
        Ok(devices)
    }
}

#[async_trait]
impl<S: ServerStorage> PushDeliveryBridge for ProtocolPushBridge<S> {
    /// Returns local presence when it covers every connection for the account.
    async fn online_update_devices(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<HashSet<i64>>, &'static str> {
        match self.presence {
            PushPresenceCoverage::Local => self.devices(app_id, user_id).await.map(Some),
            PushPresenceCoverage::Partial => Ok(None),
            PushPresenceCoverage::ClusterRequired => {
                Err("NATS push requires shared device presence")
            }
        }
    }

    /// Delivers updates to the connections matching the requested app, user and devices.
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        let target_all_devices = push_targets(notification)?.is_none();
        let deliver_span = tracing::info_span!(
            "websocket.deliver",
            delivery.stage = "websocket",
            push.type = %normalize_push_type(notification.push_type),
            delivery.target = if target_all_devices {
                "all_devices"
            } else {
                "target_devices"
            },
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let _deliver_guard = deliver_span.enter();
        let app_id = (self.normalize_app_id)(notification.app_id);
        let PushPacket {
            updates,
            delivery_range,
        } = match self.packet_for_push(notification, app_id) {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                deliver_span.record("status", "skipped");
                deliver_span.record("error.type", "none");
                return Ok(());
            }
            Err(error) => {
                deliver_span.record("status", "error");
                deliver_span.record("error.type", "device_seq_batch");
                return Err(error);
            }
        };
        let message_server = Arc::clone(&self.message_server);
        let register_receipt = self.register_receipt.clone();
        let register_range = self.register_range.clone();
        let notification = notification.clone();
        let has_update_payload = notification
            .update_message
            .as_ref()
            .is_some_and(|message| message.update.kind.is_some());

        let result = run_async_bridge(move || async move {
            let server = message_server.read().await;
            let device_target = if target_all_devices {
                "all_devices"
            } else {
                "target_devices"
            };
            let requested_devices = notification
                .device_ids
                .iter()
                .copied()
                .filter(|device_id| *device_id > 0)
                .count();
            log::info!(
                "push_bridge deliver_push start: app_scope={}, device_target={}, requested_devices={}, push_type={:?}, has_update_payload={}",
                if notification.app_id > 0 { "tenant" } else { "default" },
                device_target,
                requested_devices,
                notification.push_type,
                has_update_payload,
            );

            if target_all_devices {
                let delivered = server
                    .broadcast_update_to_user_for_app_except_device(
                        notification.user_id,
                        app_id,
                        notification.push_type.realtime_excluded_device(),
                        updates,
                    )
                    .await
                    .map_err(|error| format!("BROADCAST_FAILED: {error}"))?;
                log::info!(
                    "push_bridge broadcast_update_to_user result: app_scope={}, device_target=all_devices, delivered={}, push_type={:?}",
                    if notification.app_id > 0 { "tenant" } else { "default" },
                    delivered,
                    notification.push_type,
                );
                if delivered == 0 {
                    return Err("USER_NOT_CONNECTED: target_offline".to_string());
                }
                return Ok(());
            }

            let mut delivered = 0usize;
            for device_id in notification.device_ids.iter().copied().filter(|id| *id > 0) {
                let register = |msg_id| {
                    let Some(range) = &delivery_range else {
                        return Ok(());
                    };
                    let registered = if let Some(register) = &register_range {
                        register(
                            app_id,
                            notification.user_id,
                            device_id,
                            msg_id,
                            range.clone(),
                        )
                    } else if let Some(register) = &register_receipt {
                        register(
                            app_id,
                            notification.user_id,
                            device_id,
                            msg_id,
                            *range.end(),
                        )
                    } else {
                        Ok(())
                    };
                    registered.map_err(|_| {
                        ProtocolError::StateManagerError(DELIVERY_RECEIPT_WRITE_FAILED.into())
                    })
                };
                match server
                    .send_update_to_device_for_app_with_receipt(
                        notification.user_id,
                        app_id,
                        device_id,
                        updates.clone(),
                        register,
                    )
                    .await
                {
                    Ok(_) => delivered += 1,
                    Err(ProtocolError::StateManagerError(message))
                        if message == DELIVERY_RECEIPT_WRITE_FAILED =>
                    {
                        return Err(format!(
                            "{DELIVERY_RECEIPT_WRITE_FAILED}: app_scope={} error_type=storage_error",
                            if notification.app_id > 0 { "tenant" } else { "default" }
                        ));
                    }
                    Err(_) => {}
                }
            }
            log::info!(
                "push_bridge send_update_to_device result: app_scope={}, device_target=target_devices, requested_devices={}, delivered={}, push_type={:?}",
                if notification.app_id > 0 { "tenant" } else { "default" },
                requested_devices,
                delivered,
                notification.push_type,
            );

            if delivered == 0 {
                Err("DEVICE_NOT_CONNECTED: target_offline".to_string())
            } else {
                Ok(())
            }
        });
        match &result {
            Ok(_) => {
                deliver_span.record("status", tracing::field::display("delivered"));
                deliver_span.record("error.type", tracing::field::display("none"));
            }
            Err(reason) => {
                deliver_span.record("status", tracing::field::display("offline"));
                let error_type = if reason.starts_with("USER_NOT_CONNECTED:") {
                    "user_not_connected"
                } else if reason.starts_with("DEVICE_NOT_CONNECTED:") {
                    "device_not_connected"
                } else {
                    "delivery_error"
                };
                deliver_span.record("error.type", tracing::field::display(error_type));
            }
        }
        result
    }
}

/// Builds the compatibility updates packet for a notification.
fn build_push_updates(notification: &PushNotification) -> UkUpdates {
    if let Some(update_message) = notification.update_message.as_ref() {
        return update_message_to_uk_updates(update_message);
    }

    let update = UkUpdate { kind: None };
    let now = chrono::Utc::now().timestamp() as i32;
    UkUpdates {
        kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
            update: Some(update),
            date: now,
        })),
    }
}

/// Preserves account SEQ on compatible updates and keeps a device SEQ internal.
fn update_message_to_uk_updates(message: &UpdateMessage) -> UkUpdates {
    if message.update.kind.is_some() {
        let seq = if message.delivery_seq.is_some() {
            0
        } else {
            notification_seq_or_zero(message.seq)
        };
        let now = chrono::Utc::now().timestamp() as i32;
        return UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![message.update.clone()],
                users: Vec::new(),
                chats: Vec::new(),
                date: now,
                seq,
            })),
        };
    }

    let seq = if message.delivery_seq.is_some() {
        0
    } else {
        notification_seq_or_zero(message.seq)
    };
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: Vec::new(),
            users: Vec::new(),
            chats: Vec::new(),
            date: chrono::Utc::now().timestamp() as i32,
            seq,
        })),
    }
}

/// Preserves the historic signed 32-bit protocol sequence range.
fn notification_seq_or_zero(seq: i64) -> i32 {
    if seq <= 0 {
        0
    } else if seq > i32::MAX as i64 {
        i32::MAX
    } else {
        seq as i32
    }
}

/// Creates the delivery future on the thread that polls it, keeping the handoff small.
fn run_async_bridge<MakeFuture, F, T>(make_future: MakeFuture) -> Result<T, String>
where
    MakeFuture: FnOnce() -> F + Send,
    F: Future<Output = Result<T, String>>,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("DELIVERY_RUNTIME_UNAVAILABLE: {error}"))?;
        runtime.block_on(make_future())
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err("DELIVERY_RUNTIME_PANIC: bridge thread panicked".to_string()),
        }
    } else {
        run()
    }
}

/// Validates a notification before dispatch. `None` denotes an account broadcast.
pub fn push_targets(notification: &PushNotification) -> Result<Option<&[i64]>, &'static str> {
    if let PushType::RealtimeAccount { exclude_device_id } = notification.push_type {
        if notification.app_id <= 0
            || notification.user_id <= 0
            || !notification.device_ids.is_empty()
            || notification.seq.is_some()
            || exclude_device_id.is_some_and(|id| id <= 0)
            || !notification.update_message.as_ref().is_some_and(|message| {
                message.app_id == notification.app_id
                    && message.user_id == notification.user_id
                    && message.device_id == 0
                    && message.target_device_id.is_none()
                    && message.pts == 0
                    && message.qts == 0
                    && message.seq == 0
                    && message.pts_count == 0
                    && message.qts_count == 0
                    && message.account_seq.is_none()
                    && message.delivery_seq.is_none()
                    && crate::updates::write::delivery_class_for_update(&message.update)
                        == crate::updates::write::UpdateDeliveryClass::RealtimeOnly
            })
        {
            return Err("REALTIME_ACCOUNT_SCOPE_INVALID");
        }
        return Ok(None);
    }
    if notification.device_ids.is_empty() || notification.device_ids.iter().any(|id| *id <= 0) {
        if notification.push_type == PushType::DeviceSeqUpdate {
            return Err("DEVICE_SEQ_TARGET_REQUIRED");
        }
        return Ok(None);
    }
    if notification.push_type == PushType::DeviceSeqUpdate
        && notification
            .update_message
            .as_ref()
            .and_then(|message| message.target_device_id)
            .is_some_and(|target| notification.device_ids.iter().any(|id| *id != target))
    {
        return Err("DEVICE_SEQ_TARGET_MISMATCH");
    }
    Ok(Some(&notification.device_ids))
}

/// Uses the existing bounded telemetry labels without formatting message contents.
fn normalize_push_type(push_type: PushType) -> &'static str {
    match push_type {
        PushType::Realtime | PushType::RealtimeAccount { .. } => "realtime",
        PushType::PtsUpdate => "pts_update",
        PushType::QtsUpdate => "qts_update",
        PushType::ChannelUpdate => "channel_update",
        PushType::DeviceSeqUpdate => "device_seq_update",
        PushType::SupergroupUpdate => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{uk_update, UpdateUserTypingCtor};

    #[test]
    fn update_message_to_uk_updates_wraps_updates() {
        let message = UpdateMessage {
            app_id: 1,
            channel_id: None,
            user_id: 42,
            device_id: 0,
            pts: 10,
            qts: 0,
            seq: 11,
            event_id: None,
            update: UkUpdate {
                kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                    user_id: 7,
                    top_msg_id: Some(88),
                    action: None,
                })),
            },

            pts_count: 1,
            qts_count: 1,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        };
        let updates = update_message_to_uk_updates(&message);
        match updates.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(inner.seq, 11);
                assert!(inner.date > 0);
            }
            other => panic!("unexpected updates kind: {:?}", other),
        }
    }

    #[test]
    fn update_message_to_uk_updates_does_not_expose_l1_delivery_seq() {
        let message = UpdateMessage {
            app_id: 1,
            channel_id: None,
            user_id: 42,
            device_id: 1001,
            pts: 0,
            qts: 0,
            seq: 77,
            event_id: None,
            update: UkUpdate {
                kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                    user_id: 42,
                    top_msg_id: Some(88),
                    action: None,
                })),
            },
            pts_count: 0,
            qts_count: 0,
            target_device_id: Some(1001),
            account_seq: None,
            delivery_seq: Some(77),
        };

        let updates = update_message_to_uk_updates(&message);
        match updates.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(
                    inner.seq, 0,
                    "L1 delivery_seq must not be exposed as protocol Updates.seq"
                );
            }
            other => panic!("unexpected updates kind: {:?}", other),
        }
    }

    #[test]
    fn build_push_updates_falls_back_to_update_short_none() {
        let notification = PushNotification {
            app_id: 1,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        };
        let updates = build_push_updates(&notification);
        match updates.kind {
            Some(uk_updates::Kind::UpdateShort(inner)) => {
                assert!(inner.date > 0);
                assert!(inner.update.is_some());
            }
            other => panic!("unexpected updates kind: {:?}", other),
        }
    }

    /// Device queue records must never fan out to account-wide connections.
    #[test]
    fn device_seq_requires_explicit_positive_targets() {
        let mut notification = PushNotification {
            app_id: 7,
            user_id: 10,
            device_ids: Vec::new(),
            push_type: PushType::DeviceSeqUpdate,
            update_message: None,
            seq: Some(8),
        };
        for devices in [vec![], vec![0], vec![22, -1]] {
            notification.device_ids = devices;
            assert_eq!(
                push_targets(&notification).unwrap_err(),
                "DEVICE_SEQ_TARGET_REQUIRED"
            );
        }
        notification.device_ids = vec![22];
        assert_eq!(push_targets(&notification).unwrap(), Some(&[22][..]));
        let mut update =
            UpdateMessage::with_legacy_defaults(7, None, 10, 22, 0, 0, 8, UkUpdate::default());
        update.target_device_id = Some(22);
        notification.update_message = Some(update);
        notification.device_ids = vec![22, 23];
        assert_eq!(
            push_targets(&notification).unwrap_err(),
            "DEVICE_SEQ_TARGET_MISMATCH"
        );
        notification.push_type = PushType::Realtime;
        notification.device_ids = vec![0, 22];
        assert_eq!(push_targets(&notification).unwrap(), None);
    }
}
