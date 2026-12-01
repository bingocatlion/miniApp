//! L1 transport receipt registration and confirmation.

use std::{collections::HashMap, ops::RangeInclusive, sync::Arc};

use parking_lot::RwLock;

use crate::updates::backends::storage::UpdatesTraitBundle;
use crate::updates::traits::delivery_msg_id_map::{
    DeliveryMsgIdMapping, DeliveryMsgIdReceipt, DEFAULT_DELIVERY_MSG_ID_TTL_SECONDS,
};
use crate::updates::types::{ConfirmDeliveryResult, UpdatePartitionKey, UpdatesStorageError};

use super::seq_drain::SeqDrainer;

/// Registers outgoing transport frames and confirms their device queue positions.
#[derive(Clone, Default)]
pub struct DeviceDeliveryAcks {
    // The legacy host can register IDs before it has configured a device queue.
    legacy_receipts: Arc<RwLock<HashMap<(UpdatePartitionKey, i64), DeliveryMsgIdReceipt>>>,
}

/// Reports delivery state and whether the cumulative device cursor advanced.
#[derive(Debug)]
pub struct DeliveryConfirmation {
    pub result: ConfirmDeliveryResult,
    pub advanced: bool,
}

impl DeviceDeliveryAcks {
    /// Stores the delivered range before the host writes the transport frame.
    pub fn register_frame(
        &self,
        stores: Option<&UpdatesTraitBundle>,
        partition: UpdatePartitionKey,
        msg_id: i64,
        range: RangeInclusive<i64>,
        created_at: i64,
    ) -> Result<DeliveryMsgIdMapping, UpdatesStorageError> {
        validate_msg_id(msg_id)?;
        if *range.start() <= 0 || range.is_empty() {
            return Err(UpdatesStorageError::QueryFailed(
                "invalid L1 receipt range".into(),
            ));
        }
        let (app_id, user_id, device_id) = device_coordinates(partition)?;
        let mapping = DeliveryMsgIdMapping {
            app_id,
            user_id,
            device_id,
            msg_id,
            delivery_seq: *range.end(),
            created_at,
            expires_at: created_at.saturating_add(DEFAULT_DELIVERY_MSG_ID_TTL_SECONDS),
        };
        let receipt = DeliveryMsgIdReceipt {
            mapping,
            delivery_seq_start: Some(*range.start()),
        };
        if let Some(stores) = stores {
            stores.delivery_msg_id_map_store.put_receipt(receipt)?;
        } else {
            self.legacy_receipts
                .write()
                .insert((partition, msg_id), receipt);
        }
        tracing::debug!(?partition, msg_id, ?range, "registered L1 delivery frame");
        Ok(mapping)
    }

    /// Confirms only the positions covered by the stored transport frame.
    pub fn confirm_frame(
        &self,
        stores: Option<&UpdatesTraitBundle>,
        partition: UpdatePartitionKey,
        msg_id: i64,
    ) -> Result<DeliveryConfirmation, UpdatesStorageError> {
        validate_msg_id(msg_id)?;
        let (app_id, user_id, device_id) = device_coordinates(partition)?;
        let receipt = match stores {
            Some(stores) => stores
                .delivery_msg_id_map_store
                .get_receipt(app_id, user_id, device_id, msg_id)?,
            None => self.legacy_receipts.read().get(&(partition, msg_id)).copied(),
        }
        .ok_or_else(|| {
            UpdatesStorageError::QueryFailed(format!(
                "delivery msg_id mapping not found: app_id={app_id} user_id={user_id} device_id={device_id} msg_id={msg_id}"
            ))
        })?;

        let Some(first) = receipt.delivery_seq_start else {
            tracing::debug!(?partition, "legacy L1 receipt leaves queue for replay");
            return Self::confirm_seq(stores, partition, 0);
        };
        Self::confirm_position(stores, partition, receipt.mapping.delivery_seq, Some(first))
    }

    /// Confirms a caller-supplied cumulative position and retries any pending queue cleanup.
    pub fn confirm_seq(
        stores: Option<&UpdatesTraitBundle>,
        partition: UpdatePartitionKey,
        acked_seq: i64,
    ) -> Result<DeliveryConfirmation, UpdatesStorageError> {
        Self::confirm_position(stores, partition, acked_seq, None)
    }

    /// Applies the appropriate cursor and cleanup policy for one confirmation.
    fn confirm_position(
        stores: Option<&UpdatesTraitBundle>,
        partition: UpdatePartitionKey,
        acked_seq: i64,
        first: Option<i64>,
    ) -> Result<DeliveryConfirmation, UpdatesStorageError> {
        if acked_seq < 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "acked_seq must be non-negative".into(),
            ));
        }
        let (app_id, user_id, device_id) = device_coordinates(partition)?;
        let stores = stores.ok_or_else(|| {
            UpdatesStorageError::Unavailable("confirm_delivery requires updates new_backend".into())
        })?;
        let drainer = SeqDrainer::new(Arc::clone(&stores.seq_queue_store));
        let progress = stores.device_push_progress.as_ref();
        let confirmed = match first {
            Some(first) => drainer.confirm_delivery_range(progress, partition, first..=acked_seq),
            None => drainer.confirm_delivery(progress, partition, acked_seq),
        }?;
        Ok(DeliveryConfirmation {
            result: ConfirmDeliveryResult {
                app_id,
                user_id,
                device_id,
                acked_seq,
                last_pushed_seq: confirmed.last_pushed_seq,
                deleted_count: confirmed.deleted_count,
            },
            advanced: confirmed.last_pushed_seq > confirmed.previous_seq,
        })
    }
}

/// Validates the transport ID before either registering or looking up a receipt.
fn validate_msg_id(msg_id: i64) -> Result<(), UpdatesStorageError> {
    if msg_id <= 0 {
        return Err(UpdatesStorageError::QueryFailed(
            "msg_id must be positive".into(),
        ));
    }
    Ok(())
}

/// Rejects partitions that cannot own a device receipt.
fn device_coordinates(
    partition: UpdatePartitionKey,
) -> Result<(i64, i64, i64), UpdatesStorageError> {
    match partition {
        UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } => Ok((app_id, user_id, device_id)),
        _ => Err(UpdatesStorageError::QueryFailed(
            "expected a device queue for L1 delivery".into(),
        )),
    }
}
