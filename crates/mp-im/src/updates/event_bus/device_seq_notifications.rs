//! Publication of committed PostgreSQL device queue ranges.

use std::{sync::Arc, time::Duration};

use crate::runtime::{stop_requested, PeriodicTask};
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::types::{UpdatePartitionKey, UpdatesStorageError};

/// Publishes inline for local producers. A broker uses the durable worker for real confirmation.
pub(crate) fn notify_inline(
    postgres: &DieselUpdatesBackend,
    producer: &dyn UpdatesEventProducer,
    key: UpdatePartitionKey,
    source_id: &str,
) -> Result<bool, UpdatesStorageError> {
    if !producer.publishes_immediately() {
        return Ok(false);
    }
    postgres.notify_device_seq(key, source_id, |event| producer.publish(event))
}

/// Retries committed device ranges until confirmation, acknowledgement by the device, or expiry.
pub fn spawn_device_seq_notifications(
    postgres: Arc<DieselUpdatesBackend>,
    producer: Arc<dyn UpdatesEventProducer>,
) -> PeriodicTask {
    let runtime = tokio::runtime::Handle::current();
    PeriodicTask::spawn_blocking_with_stop(
        "device-seq-notifications",
        Duration::from_millis(250),
        Duration::ZERO,
        move |stop| {
            let pending = match postgres.pending_device_seq_notifications(64) {
                Ok(pending) => pending,
                Err(error) => {
                    tracing::warn!(%error, "Could not scan committed device notifications");
                    return;
                }
            };
            for receipt in pending {
                if stop_requested(Some(&stop)) {
                    break;
                }
                let Some(key @ UpdatePartitionKey::Device { .. }) =
                    UpdatePartitionKey::from_db_key(&receipt.device_seq_partition)
                else {
                    tracing::error!("Invalid partition on a committed device notification");
                    if let Err(error) = postgres.defer_device_seq_notification(&receipt) {
                        tracing::warn!(%error, "Could not defer committed device notification");
                    }
                    continue;
                };
                let result = postgres.notify_device_seq(key, &receipt.event_id, |event| {
                    runtime.block_on(async {
                        tokio::time::timeout(
                            Duration::from_secs(3),
                            producer.publish_confirmed(event),
                        )
                        .await
                        .map_err(|_| {
                            UpdatesStorageError::Unavailable(
                                "device notification confirmation timed out".into(),
                            )
                        })?
                    })
                });
                if let Err(error) = result {
                    tracing::warn!(%error, "Committed device notification is still pending");
                    if let Err(error) = postgres.defer_device_seq_notification(&receipt) {
                        tracing::warn!(%error, "Could not defer committed device notification");
                    }
                }
            }
        },
    )
}
