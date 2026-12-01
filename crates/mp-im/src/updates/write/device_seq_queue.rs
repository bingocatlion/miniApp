//! Compatibility device sequence queue entry points.

use std::sync::Arc;

use im_protocol::protocol::UkUpdate;

#[cfg(feature = "postgres")]
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::{
    backends::storage::UpdatesTraitBundle,
    traits::event_bus::UpdatesEventProducer,
    types::{UpdateMessage, UpdatePartitionKey, UpdatesStorageError},
};

use super::{
    seq_deliverer::{SeqDeliverOutput, SeqDeliverer},
    seq_drain::SeqDrainer,
};

/// Uses the selected Updates stores for L1 writes and non-destructive replay.
pub struct DeviceSeqQueue<'a> {
    backend: Option<&'a UpdatesTraitBundle>,
    #[cfg(feature = "postgres")]
    postgres: Option<&'a DieselUpdatesBackend>,
}

impl<'a> DeviceSeqQueue<'a> {
    /// Borrows the selected compatibility queue and position stores.
    pub fn new(backend: Option<&'a UpdatesTraitBundle>) -> Self {
        Self {
            backend,
            #[cfg(feature = "postgres")]
            postgres: None,
        }
    }

    /// Uses native transactions when the queue and counter share PostgreSQL.
    #[cfg(feature = "postgres")]
    pub fn with_postgres(mut self, postgres: Option<&'a DieselUpdatesBackend>) -> Self {
        self.postgres = postgres;
        self
    }

    /// Queues a batch and publishes its notification through the available producer.
    pub fn write(
        &self,
        device: UpdatePartitionKey,
        date: i64,
        updates: Vec<UkUpdate>,
        producer: impl FnOnce() -> Option<Arc<dyn UpdatesEventProducer>>,
    ) -> Result<SeqDeliverOutput, UpdatesStorageError> {
        let backend = self.backend.ok_or_else(|| {
            UpdatesStorageError::Unavailable(
                "write_device_seq_update requires updates new_backend".into(),
            )
        })?;
        let UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } = device
        else {
            return Err(UpdatesStorageError::QueryFailed(
                "device sequence requires a device partition".into(),
            ));
        };
        let event_producer = producer().ok_or_else(|| {
            UpdatesStorageError::Unavailable(
                "write_device_seq_update requires updates event bus producer".into(),
            )
        })?;
        let deliverer = SeqDeliverer::new(
            Arc::clone(&backend.delivery_seq_counter),
            Arc::clone(&backend.seq_queue_store),
            event_producer,
        );
        #[cfg(feature = "postgres")]
        if let Some(postgres) = self.postgres {
            return deliverer.deliver_on_postgres(postgres, device, date, updates);
        }
        deliverer.deliver(app_id, user_id, device_id, date, updates)
    }

    /// Loads the contiguous unacknowledged part of a published batch.
    pub fn pending_batch(
        &self,
        device: UpdatePartitionKey,
        first: i64,
        last: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        let backend = self.backend.ok_or_else(|| {
            UpdatesStorageError::Unavailable("device delivery batch requires a queue".into())
        })?;
        SeqDrainer::new(Arc::clone(&backend.seq_queue_store)).pending_delivery_batch(
            backend.device_push_progress.as_ref(),
            device,
            first,
            last,
        )
    }

    /// Restores online retention and reads queue entries without deleting them.
    pub fn replay(
        &self,
        device: UpdatePartitionKey,
        after_seq: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        if after_seq < 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "after_seq must be non-negative".into(),
            ));
        }
        if !matches!(device, UpdatePartitionKey::Device { .. }) {
            return Err(UpdatesStorageError::QueryFailed(
                "device sequence requires a device partition".into(),
            ));
        }
        let backend = self.backend.ok_or_else(|| {
            UpdatesStorageError::Unavailable(
                "replay_device_seq_updates requires updates new_backend".into(),
            )
        })?;
        let drainer = SeqDrainer::new(Arc::clone(&backend.seq_queue_store));
        drainer.on_device_online(device)?;
        drainer.drain_pending(device, after_seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::{
        backends::storage::UpdatesStorage,
        config::{UpdatesConfig, UpdatesStorageBackend},
        event_bus::InMemoryBasuEventBus,
        traits::event_bus::UpdatesEventConsumer,
        types::{PushType, UpdatesEvent},
    };

    /// Replay retains the full unacknowledged batch and does not advance account SEQ.
    #[test]
    fn should_publish_and_replay_the_same_scoped_l1_batch_without_the_host() {
        let backend = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..Default::default()
        })
        .build_trait_bundle()
        .unwrap();
        let queue = DeviceSeqQueue::new(Some(&backend));
        let bus = Arc::new(InMemoryBasuEventBus::new());
        let device = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let other_device = UpdatePartitionKey::Device {
            app_id: 10,
            user_id: 42,
            device_id: 7,
        };
        let account = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };

        let written = queue
            .write(device, 123, vec![UkUpdate::default(); 2], || {
                Some(bus.clone())
            })
            .unwrap();
        assert_eq!((written.seq_start, written.seq), (1, 2));
        assert_eq!(written.enqueued_messages.len(), 2);
        let notifications = bus.poll_batch(10).unwrap();
        let [UpdatesEvent::PushNotification(notice)] = notifications.as_slice() else {
            panic!("expected one online notification");
        };
        assert_eq!((notice.app_id, notice.user_id), (9, 42));
        assert_eq!(notice.push_type, PushType::DeviceSeqUpdate);
        assert_eq!(notice.device_ids, vec![7]);
        assert_eq!(notice.seq, Some(2));
        assert_eq!(
            notice.update_message.as_ref().unwrap().delivery_seq,
            Some(1)
        );

        let remaining = queue.replay(device, 1).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].delivery_seq, Some(2));
        assert!(queue.replay(other_device, 0).unwrap().is_empty());
        let pending = queue.pending_batch(device, 1, 2).unwrap();
        assert_eq!(
            pending
                .iter()
                .map(|row| row.delivery_seq.unwrap())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            backend
                .account_seq_counter
                .current_account_seq(account)
                .unwrap(),
            0
        );
    }
}
