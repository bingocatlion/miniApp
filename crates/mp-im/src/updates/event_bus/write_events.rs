//! Applies ordered Updates writes using shared storage or the legacy state bridge.

use std::sync::Arc;

use im_protocol::protocol::UkUpdate;

use crate::routing::update_state::UpdateStateManager;
#[cfg(feature = "postgres")]
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::backends::storage::UpdatesTraitBundle;
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::traits::event_dedup::event_dedup_expiry;
use crate::updates::types::{UpdateMessage, UpdatePartitionKey};
use crate::updates::write::seq_deliverer::SeqDeliverer;

/// Chooses the storage used by the batch consumer.
#[derive(Clone, Copy)]
pub enum WriteEventStorage<'a> {
    Legacy(&'a UpdateStateManager),
    Repository(&'a UpdatesTraitBundle),
}

/// Applies PTS, QTS and device SEQ events within the supplied storage scope.
pub struct WriteEventApplier<'a> {
    storage: WriteEventStorage<'a>,
    producer: Option<&'a Arc<dyn UpdatesEventProducer>>,
    #[cfg(feature = "postgres")]
    postgres_fixed_writes: Option<&'a DieselUpdatesBackend>,
    observe_claim: &'a dyn Fn(Result<bool, ()>),
}

/// Identifies a native device transaction error whose original event ID can be retried.
pub(super) const POSTGRES_DEVICE_SEQ_REPLAY_PREFIX: &str =
    "POSTGRES_DEVICE_SEQ_TRANSACTION_FAILED ";
/// Identifies a notification error after the native device batch committed.
pub(super) const POSTGRES_DEVICE_SEQ_PUBLICATION_PREFIX: &str =
    "POSTGRES_DEVICE_SEQ_PUBLICATION_FAILED ";

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventClaimStatus {
    NoEventId,
    Claimed,
    Duplicate,
}

impl EventClaimStatus {
    /// Encodes the status used by the existing dead-letter diagnostic and retry policy.
    fn as_str(self) -> &'static str {
        match self {
            Self::NoEventId => "no_event_id",
            Self::Claimed => "claimed",
            Self::Duplicate => "duplicate",
        }
    }
}

impl<'a> WriteEventApplier<'a> {
    /// Receives storage, optional device SEQ publication and the host's dedup metric callback.
    /// The observer receives newly claimed (`Ok(true)`), duplicate (`Ok(false)`) or failed claims.
    pub fn new(
        storage: WriteEventStorage<'a>,
        producer: Option<&'a Arc<dyn UpdatesEventProducer>>,
        observe_claim: &'a dyn Fn(Result<bool, ()>),
    ) -> Self {
        Self {
            storage,
            producer,
            #[cfg(feature = "postgres")]
            postgres_fixed_writes: None,
            observe_claim,
        }
    }

    /// Uses the co-located PostgreSQL counter, journal and dedup stores for native writes.
    ///
    /// The host selects this only when the repository bundle follows the same native storage.
    #[cfg(feature = "postgres")]
    pub fn with_postgres_fixed_writes(mut self, backend: Option<&'a DieselUpdatesBackend>) -> Self {
        self.postgres_fixed_writes = backend;
        self
    }

    /// Observes the transaction result for an event ID only after commit or rollback.
    #[cfg(feature = "postgres")]
    fn apply_postgres_fixed(
        &self,
        key: UpdatePartitionKey,
        message: &UpdateMessage,
    ) -> Option<Result<(), String>> {
        let backend = self.postgres_fixed_writes?;
        let result = backend.apply_fixed_update(key, message, Some(event_dedup_expiry()));
        if message.event_id.is_some() {
            (self.observe_claim)(result.as_ref().copied().map_err(|_| ()));
        }
        Some(result.map(|_| ()).map_err(|error| error.to_string()))
    }

    /// Advances the account PTS and records its associated update.
    pub fn write_pts(&self, message: &UpdateMessage) -> Result<(), String> {
        if message.pts <= 0 {
            return Err("PTS_INVALID".to_string());
        }
        match self.storage {
            WriteEventStorage::Legacy(state) => {
                state.advance_state_for_app_user(
                    message.app_id,
                    message.user_id,
                    message.pts,
                    message.seq,
                );
                state.record_update_for_app_user(
                    message.app_id,
                    message.user_id,
                    message.pts,
                    message.update.clone(),
                );
                Ok(())
            }
            WriteEventStorage::Repository(backend) => {
                let key = UpdatePartitionKey::User {
                    app_id: message.app_id,
                    user_id: message.user_id,
                };
                #[cfg(feature = "postgres")]
                if let Some(result) = self.apply_postgres_fixed(key, message) {
                    return result;
                }
                let claim = self
                    .claim(backend, message.event_id.as_deref())
                    .map_err(|reason| format_pts_claim_failure(message, reason))?;
                if claim == EventClaimStatus::Duplicate {
                    return Ok(());
                }
                backend
                    .pts_counter
                    .advance_pts_to(key, message.pts)
                    .map_err(|error| format_pts_write_failure(message, claim, error.to_string()))?;
                backend
                    .pts_message_store
                    .append_pts_message(key, message.clone())
                    .map_err(|error| format_pts_write_failure(message, claim, error.to_string()))
            }
        }
    }

    /// Advances the device QTS and records its associated update.
    pub fn write_qts(&self, message: &UpdateMessage) -> Result<(), String> {
        if message.qts < 0 {
            return Err("QTS_INVALID".to_string());
        }
        match self.storage {
            WriteEventStorage::Legacy(state) => {
                state.apply_qts_update_for_app_device(
                    message.app_id,
                    message.user_id,
                    message.device_id,
                    message.qts,
                    message.update.clone(),
                );
                Ok(())
            }
            WriteEventStorage::Repository(backend) => {
                let key = UpdatePartitionKey::Device {
                    app_id: message.app_id,
                    user_id: message.user_id,
                    device_id: message.device_id,
                };
                #[cfg(feature = "postgres")]
                if let Some(result) = self.apply_postgres_fixed(key, message) {
                    return result;
                }
                let claim = self
                    .claim(backend, message.event_id.as_deref())
                    .map_err(|reason| format_qts_claim_failure(message, reason))?;
                if claim == EventClaimStatus::Duplicate {
                    return Ok(());
                }
                backend
                    .qts_counter
                    .advance_qts_to(key, message.qts)
                    .map_err(|error| format_qts_write_failure(message, claim, error.to_string()))?;
                backend
                    .qts_message_store
                    .append_qts_message(key, message.clone())
                    .map_err(|error| format_qts_write_failure(message, claim, error.to_string()))
            }
        }
    }

    /// Advances the channel PTS and records its associated update.
    pub fn write_channel(&self, message: &UpdateMessage) -> Result<(), String> {
        let channel_id = message
            .channel_id
            .ok_or_else(|| "CHANNEL_ID_REQUIRED".to_string())?;
        if message.pts <= 0 {
            return Err("PTS_INVALID".to_string());
        }
        match self.storage {
            WriteEventStorage::Legacy(state) => {
                state.apply_channel_update_for_app(
                    message.app_id,
                    channel_id,
                    message.pts,
                    message.update.clone(),
                );
                Ok(())
            }
            WriteEventStorage::Repository(backend) => {
                let key = UpdatePartitionKey::Channel {
                    app_id: message.app_id,
                    channel_id,
                };
                #[cfg(feature = "postgres")]
                if let Some(result) = self.apply_postgres_fixed(key, message) {
                    return result;
                }
                let claim = self
                    .claim(backend, message.event_id.as_deref())
                    .map_err(|reason| format_channel_claim_failure(message, reason))?;
                if claim == EventClaimStatus::Duplicate {
                    return Ok(());
                }
                backend
                    .pts_counter
                    .advance_pts_to(key, message.pts)
                    .map_err(|error| {
                        format_channel_write_failure(message, claim, error.to_string())
                    })?;
                backend
                    .channel_message_store
                    .append_channel_message(key, message.clone())
                    .map_err(|error| {
                        format_channel_write_failure(message, claim, error.to_string())
                    })
            }
        }
    }

    /// Enqueues device-only updates and publishes a delivery notification.
    pub fn write_device_seq(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        event_id: Option<&str>,
        updates: &[UkUpdate],
    ) -> Result<(), String> {
        let WriteEventStorage::Repository(backend) = self.storage else {
            return Err("NEW_BACKEND_REQUIRED_FOR_DEVICE_SEQ_UPDATE".to_string());
        };
        let producer = self
            .producer
            .ok_or_else(|| "EVENT_PRODUCER_REQUIRED_FOR_DEVICE_SEQ_UPDATE".to_string())?;
        #[cfg(feature = "postgres")]
        if let Some(postgres) = self.postgres_fixed_writes {
            let key = UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            };
            let result = postgres.persist_device_seq(key, date, event_id, updates);
            if event_id.is_some() {
                (self.observe_claim)(
                    result
                        .as_ref()
                        .map(|output| output.is_some())
                        .map_err(|_| ()),
                );
            }
            let output = result.map_err(|error| {
                let reason = format_device_seq_claim_failure(
                    app_id,
                    user_id,
                    device_id,
                    event_id,
                    error.to_string(),
                );
                if event_id.is_some() {
                    format!("{POSTGRES_DEVICE_SEQ_REPLAY_PREFIX}{reason}")
                } else {
                    reason
                }
            })?;
            if let Some(event_id) = event_id {
                return super::device_seq_notifications::notify_inline(
                    postgres,
                    producer.as_ref(),
                    key,
                    event_id,
                )
                .map(|_| ())
                .map_err(|error| {
                    let reason = format_device_seq_write_failure(
                        app_id,
                        user_id,
                        device_id,
                        Some(event_id),
                        EventClaimStatus::Claimed,
                        error.to_string(),
                    );
                    format!("{POSTGRES_DEVICE_SEQ_PUBLICATION_PREFIX}{reason}")
                });
            }
            let Some(output) = output else {
                return Ok(());
            };
            return producer
                .publish(output.notification(app_id, user_id, device_id))
                .map_err(|error| {
                    format_device_seq_write_failure(
                        app_id,
                        user_id,
                        device_id,
                        event_id,
                        EventClaimStatus::NoEventId,
                        error.to_string(),
                    )
                });
        }
        let claim = self.claim(backend, event_id).map_err(|reason| {
            format_device_seq_claim_failure(app_id, user_id, device_id, event_id, reason)
        })?;
        if claim == EventClaimStatus::Duplicate {
            return Ok(());
        }
        SeqDeliverer::new(
            Arc::clone(&backend.delivery_seq_counter),
            Arc::clone(&backend.seq_queue_store),
            Arc::clone(producer),
        )
        .deliver(app_id, user_id, device_id, date, updates.to_vec())
        .map(|_| ())
        .map_err(|error| {
            format_device_seq_write_failure(
                app_id,
                user_id,
                device_id,
                event_id,
                claim,
                error.to_string(),
            )
        })
    }

    /// Claims an event for seven days and reports a bounded outcome to the caller.
    fn claim(
        &self,
        backend: &UpdatesTraitBundle,
        event_id: Option<&str>,
    ) -> Result<EventClaimStatus, String> {
        let Some(event_id) = event_id else {
            return Ok(EventClaimStatus::NoEventId);
        };
        let expires_at = event_dedup_expiry();
        let result = backend.event_dedup_store.claim_event(event_id, expires_at);
        (self.observe_claim)(result.as_ref().copied().map_err(|_| ()));
        match result {
            Ok(true) => Ok(EventClaimStatus::Claimed),
            Ok(false) => Ok(EventClaimStatus::Duplicate),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Records a account PTS claim failure before advancing storage.
fn format_pts_claim_failure(message: &UpdateMessage, reason: String) -> String {
    format!(
        "event_type=WritePts event_id={} app_id={} user_id={} pts={} \
         claim_status=error watermark_may_have_advanced=false reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.pts,
        reason,
    )
}

/// Records a account PTS write failure and marks its position as potentially advanced.
fn format_pts_write_failure(
    message: &UpdateMessage,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WritePts event_id={} app_id={} user_id={} pts={} \
         claim_status={} watermark_may_have_advanced=true reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.pts,
        claim_status.as_str(),
        reason,
    )
}

/// Records a device QTS claim failure before advancing storage.
fn format_qts_claim_failure(message: &UpdateMessage, reason: String) -> String {
    format!(
        "event_type=WriteQts event_id={} app_id={} user_id={} device_id={} qts={} \
         claim_status=error watermark_may_have_advanced=false reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.device_id,
        message.qts,
        reason,
    )
}

/// Records a device QTS write failure and marks its position as potentially advanced.
fn format_qts_write_failure(
    message: &UpdateMessage,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WriteQts event_id={} app_id={} user_id={} device_id={} qts={} \
         claim_status={} watermark_may_have_advanced=true reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.device_id,
        message.qts,
        claim_status.as_str(),
        reason,
    )
}

/// Records a channel PTS claim failure before advancing storage.
fn format_channel_claim_failure(message: &UpdateMessage, reason: String) -> String {
    format!(
        "event_type=WriteChannel event_id={} app_id={} channel_id={} pts={} \
         claim_status=error watermark_may_have_advanced=false reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.channel_id.unwrap_or_default(),
        message.pts,
        reason,
    )
}

/// Records a channel PTS write failure and marks its position as potentially advanced.
fn format_channel_write_failure(
    message: &UpdateMessage,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WriteChannel event_id={} app_id={} channel_id={} pts={} \
         claim_status={} watermark_may_have_advanced=true reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.channel_id.unwrap_or_default(),
        message.pts,
        claim_status.as_str(),
        reason,
    )
}

/// Records a device SEQ claim failure before advancing storage.
fn format_device_seq_claim_failure(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    event_id: Option<&str>,
    reason: String,
) -> String {
    format!(
        "event_type=WriteDeviceSeqUpdate event_id={} app_id={} user_id={} device_id={} \
         claim_status=error delivery_seq_may_have_advanced=false reason={}",
        event_id.unwrap_or("<none>"),
        app_id,
        user_id,
        device_id,
        reason,
    )
}

/// Records a device SEQ write failure and marks its position as potentially advanced.
fn format_device_seq_write_failure(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    event_id: Option<&str>,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WriteDeviceSeqUpdate event_id={} app_id={} user_id={} device_id={} \
         claim_status={} delivery_seq_may_have_advanced=true reason={}",
        event_id.unwrap_or("<none>"),
        app_id,
        user_id,
        device_id,
        claim_status.as_str(),
        reason,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    use crate::updates::backends::storage::UpdatesStorage;
    use crate::updates::config::{UpdatesConfig, UpdatesStorageBackend};
    use crate::updates::event_bus::InMemoryBasuEventBus;
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::types::{UpdatePartitionKey, UpdatesEvent};

    /// Opens an independent backend and exercises the same repository bundle as the host.
    fn bundle() -> UpdatesTraitBundle {
        UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..UpdatesConfig::default()
        })
        .build_trait_bundle()
        .expect("memory repositories")
    }

    /// A node consuming a remote event exposes its channel head and payload in that host only.
    #[test]
    fn should_apply_legacy_channel_events_to_the_host_used_for_difference() {
        use im_protocol::protocol::{
            uk_update, updates_channel_difference, UpdateDeleteChannelMessagesCtor,
        };

        use crate::updates::{
            backends::memory::MemoryQtsCounter, read::UpdatesReader,
            write::build_write_channel_event,
        };

        let legacy = UpdateStateManager::with_default_app_id(|| 1);
        let applier = WriteEventApplier::new(WriteEventStorage::Legacy(&legacy), None, &|_| {});
        let channel_id = 95;
        let progress = MemoryQtsCounter::default();
        let reader = UpdatesReader::new(&legacy, None, &progress);
        for (app_id, id) in [(9, 101), (10, 102)] {
            let update = UkUpdate {
                kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                    UpdateDeleteChannelMessagesCtor {
                        channel_id,
                        messages: vec![id],
                        pts: 1,
                        pts_count: 1,
                    },
                )),
            };
            let UpdatesEvent::WriteChannel(message) =
                build_write_channel_event(app_id, channel_id, 7, 1, 0, update.clone())
            else {
                unreachable!("channel write");
            };
            applier.write_channel(&message).unwrap();
            assert!(legacy
                .channel_updates_since(channel_id, 0)
                .updates
                .is_empty());
            assert_eq!(
                legacy
                    .get_channel_state_for_app(app_id, channel_id)
                    .unwrap()
                    .pts,
                1
            );
            let result = reader
                .get_channel_difference(app_id, channel_id, 0, 10)
                .unwrap();
            let Some(updates_channel_difference::Kind::UpdatesChannelDifference(result)) =
                result.kind
            else {
                panic!("remote event must be visible in its host's channel difference");
            };
            assert_eq!(result.other_updates, vec![update]);
        }
        assert!(legacy.get_channel_state(channel_id).is_none());
    }

    /// A receiving node can serve QTS difference without allocating a position locally.
    #[test]
    fn should_expose_consumed_qts_at_the_device_watermark() {
        use im_protocol::protocol::{
            uk_update, updates_difference, UpdateNewEncryptedMessageCtor,
            UpdatesGetDifferenceRequest,
        };

        use crate::updates::{
            backends::memory::MemoryQtsCounter, read::UpdatesReader, types::GetStateContext,
            write::build_write_qts_event,
        };

        let legacy = UpdateStateManager::new();
        let applier = WriteEventApplier::new(WriteEventStorage::Legacy(&legacy), None, &|_| {});
        let progress = MemoryQtsCounter::default();
        let reader = UpdatesReader::new(&legacy, None, &progress);
        let scope = GetStateContext {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: None,
                    qts: 1,
                },
            )),
        };
        let UpdatesEvent::WriteQts(message) = build_write_qts_event(9, 42, 7, 1, 0, update.clone())
        else {
            unreachable!("device QTS write");
        };

        applier.write_qts(&message).unwrap();

        let snapshot = reader.get_state(scope, |_| 0).state;
        assert_eq!((snapshot.pts, snapshot.seq, snapshot.qts), (0, 0, 1));
        let difference = reader
            .get_difference(scope, &UpdatesGetDifferenceRequest::default(), |_| 0)
            .unwrap();
        let Some(updates_difference::Kind::UpdatesDifference(difference)) = difference.kind else {
            panic!("expected the device's consumed update");
        };
        assert_eq!(difference.other_updates, vec![update]);

        for other in [
            GetStateContext {
                app_id: 10,
                ..scope
            },
            GetStateContext {
                device_id: 8,
                ..scope
            },
        ] {
            assert_eq!(reader.get_state(other, |_| 0).state.qts, 0);
            assert!(legacy
                .qts_updates_since_for_app_device(other.app_id, other.user_id, other.device_id, 0)
                .updates
                .is_empty());
        }
    }

    /// Checks account, device and channel scopes, including validation before claiming an ID.
    #[test]
    fn repository_writes_advance_the_selected_partitions_and_skip_duplicates() {
        let backend = bundle();
        let claims = RefCell::new(Vec::new());
        let observe = |result| claims.borrow_mut().push(result);
        let applier =
            WriteEventApplier::new(WriteEventStorage::Repository(&backend), None, &observe);
        let mut message =
            UpdateMessage::with_legacy_defaults(7, None, 10, 22, 0, -1, 3, UkUpdate::default());
        message.event_id = Some("account".into());
        assert_eq!(applier.write_pts(&message).unwrap_err(), "PTS_INVALID");
        assert_eq!(applier.write_qts(&message).unwrap_err(), "QTS_INVALID");
        assert_eq!(
            applier.write_channel(&message).unwrap_err(),
            "CHANNEL_ID_REQUIRED"
        );
        assert!(claims.borrow().is_empty());

        message.pts = 4;
        applier.write_pts(&message).unwrap();
        message.pts = 8;
        applier.write_pts(&message).unwrap();
        let account = UpdatePartitionKey::User {
            app_id: 7,
            user_id: 10,
        };
        let rows = backend
            .pts_message_store
            .list_pts_messages_since(account, 0)
            .unwrap();
        assert_eq!(rows.iter().map(|row| row.pts).collect::<Vec<_>>(), [4]);

        message.event_id = Some("device".into());
        message.qts = 6;
        applier.write_qts(&message).unwrap();
        let device = UpdatePartitionKey::Device {
            app_id: 7,
            user_id: 10,
            device_id: 22,
        };
        let rows = backend
            .qts_message_store
            .list_qts_messages_since(device, 0)
            .unwrap();
        assert_eq!(rows.iter().map(|row| row.qts).collect::<Vec<_>>(), [6]);

        message.event_id = Some("channel".into());
        message.channel_id = Some(95);
        applier.write_channel(&message).unwrap();
        let channel = UpdatePartitionKey::Channel {
            app_id: 7,
            channel_id: 95,
        };
        let rows = backend
            .channel_message_store
            .list_channel_messages_since(channel, 0)
            .unwrap();
        assert_eq!(rows.iter().map(|row| row.pts).collect::<Vec<_>>(), [8]);
        assert_eq!(
            &*claims.borrow(),
            &[Ok(true), Ok(false), Ok(true), Ok(true)]
        );
    }

    /// A missing producer leaves the durable event eligible when configuration becomes available.
    #[test]
    fn missing_producer_leaves_device_seq_write_eligible_for_retry() {
        let backend = bundle();
        let claims = RefCell::new(Vec::new());
        let observe = |result| claims.borrow_mut().push(result);
        let updates = [UkUpdate::default()];
        let apply = |producer| {
            WriteEventApplier::new(WriteEventStorage::Repository(&backend), producer, &observe)
                .write_device_seq(7, 10, 22, 100, Some("device-seq"), &updates)
        };
        assert_eq!(
            apply(None).unwrap_err(),
            "EVENT_PRODUCER_REQUIRED_FOR_DEVICE_SEQ_UPDATE"
        );
        assert!(
            claims.borrow().is_empty(),
            "dependency failure must not reserve the event ID"
        );
        let bus = Arc::new(InMemoryBasuEventBus::new());
        let producer: Arc<dyn UpdatesEventProducer> = bus.clone();
        apply(Some(&producer)).unwrap();
        apply(Some(&producer)).unwrap();
        let events = bus.poll_batch(10).unwrap();
        assert!(
            matches!(events.as_slice(), [UpdatesEvent::PushNotification(note)] if note.device_ids == [22] && note.seq == Some(1))
        );
        assert_eq!(&*claims.borrow(), &[Ok(true), Ok(false)]);
    }
}
