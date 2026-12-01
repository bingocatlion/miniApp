#![cfg(feature = "server")]

use std::ops::RangeInclusive;

use im_protocol::protocol::UkUpdate;
use mp_im::updates::{
    backends::storage::{UpdatesStorage, UpdatesTraitBundle},
    config::{UpdatesConfig, UpdatesStorageBackend},
    traits::delivery_msg_id_map::{DeliveryMsgIdMapping, DEFAULT_DELIVERY_MSG_ID_TTL_SECONDS},
    types::{UpdateMessage, UpdatePartitionKey},
    write::delivery_acks::DeviceDeliveryAcks,
};

const DEVICE: UpdatePartitionKey = UpdatePartitionKey::Device {
    app_id: 9,
    user_id: 42,
    device_id: 3,
};

/// Creates actual in-memory Updates stores and enqueues the supplied device positions.
fn stores_with_queued_deliveries(positions: RangeInclusive<i64>) -> UpdatesTraitBundle {
    let stores = UpdatesStorage::new(UpdatesConfig {
        storage_backend: UpdatesStorageBackend::Memory,
        ..UpdatesConfig::default()
    })
    .build_trait_bundle()
    .unwrap();
    for seq in positions {
        stores
            .seq_queue_store
            .enqueue(
                DEVICE,
                UpdateMessage {
                    app_id: 9,
                    channel_id: None,
                    user_id: 42,
                    device_id: 3,
                    pts: 0,
                    qts: 0,
                    seq,
                    pts_count: 0,
                    qts_count: 0,
                    target_device_id: Some(3),
                    account_seq: None,
                    delivery_seq: Some(seq),
                    event_id: None,
                    update: UkUpdate { kind: None },
                },
            )
            .unwrap();
    }
    stores
}

/// A receiving node can settle a frame using only the shared stores and the authenticated scope.
#[test]
fn should_settle_only_the_registered_range_when_another_node_receives_the_ack() {
    // given
    let stores = stores_with_queued_deliveries(1..=4);
    let now = chrono::Utc::now().timestamp();
    let writer = DeviceDeliveryAcks::default();
    writer
        .register_frame(Some(&stores), DEVICE, 80, 2..=3, now)
        .unwrap();
    let receiver = DeviceDeliveryAcks::default();

    // when
    let outcome = receiver.confirm_frame(Some(&stores), DEVICE, 80).unwrap();

    // then
    assert_eq!(outcome.result.acked_seq, 3);
    assert_eq!(outcome.result.deleted_count, 2);
    assert_eq!(outcome.result.last_pushed_seq, 0);
    assert!(!outcome.advanced);
    let remaining = stores.seq_queue_store.get_after(DEVICE, 0, 4).unwrap();
    assert_eq!(
        remaining
            .into_iter()
            .map(|row| row.delivery_seq)
            .collect::<Vec<_>>(),
        vec![Some(1), Some(4)]
    );
}

/// A receipt written before the first position was persisted leaves the entire queue replayable.
#[test]
fn should_preserve_the_queue_when_an_older_mapping_has_no_range_start() {
    // given
    let stores = stores_with_queued_deliveries(1..=2);
    let now = chrono::Utc::now().timestamp();
    stores
        .delivery_msg_id_map_store
        .put_mapping(DeliveryMsgIdMapping {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            msg_id: 80,
            delivery_seq: 2,
            created_at: now,
            expires_at: now + DEFAULT_DELIVERY_MSG_ID_TTL_SECONDS,
        })
        .unwrap();
    let receiver = DeviceDeliveryAcks::default();

    // when
    let outcome = receiver.confirm_frame(Some(&stores), DEVICE, 80).unwrap();

    // then
    assert_eq!(outcome.result.acked_seq, 0);
    assert_eq!(outcome.result.last_pushed_seq, 0);
    assert_eq!(outcome.result.deleted_count, 0);
    assert!(!outcome.advanced);
    assert_eq!(stores.seq_queue_store.count(DEVICE).unwrap(), 2);
}
