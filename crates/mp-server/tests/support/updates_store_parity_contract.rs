//! Backend-generic Updates store contracts (ADR-0022 O-2, "parity by construction").
//!
//! The SAME assertions run against the PostgreSQL Updates backend (`DieselPgUpdatesBackend` +
//! `DieselPgCounters`) and the optional Scylla backend (`ScyllaUpdatesBackend`) from
//! `tests/updates_store_parity_contract_test.rs`. Contracts take trait objects only and use fresh
//! partition keys, so they can share one database or keyspace. Backend-specific behaviour (Scylla
//! materialized views, PG partition shards) stays in the per-backend suites.

#![allow(dead_code)]

use im_protocol::protocol::UkUpdate;
use mp_server::updates::traits::counters::{
    DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use mp_server::updates::traits::delivery_msg_id_map::{
    DeliveryMsgIdMapStore, DeliveryMsgIdMapping, DeliveryMsgIdReceipt,
};
use mp_server::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use mp_server::updates::traits::push_progress::DevicePushProgress;
use mp_server::updates::traits::seq_queue::SeqQueueStore;
use mp_server::updates::types::{UpdateMessage, UpdatePartitionKey};
use uuid::Uuid;

/// Positive id from a fresh UUID so repeated runs on one store never collide.
pub fn unique_id() -> i64 {
    (Uuid::new_v4().as_u128() as i64 & 0x0000_FFFF_FFFF_FFFF).max(1)
}

/// Competing writers reserve disjoint, contiguous ranges of the same device counter.
pub fn delivery_seq_ranges_contract(counter: &dyn DeliverySeqCounter) {
    let key = UpdatePartitionKey::Device {
        app_id: 71,
        user_id: unique_id(),
        device_id: unique_id(),
    };
    let barrier = std::sync::Barrier::new(2);
    let reserve = |count| {
        barrier.wait();
        let end = counter
            .advance_delivery_seq(key, count)
            .expect("reserve batch");
        (end - count + 1, end)
    };
    let mut ranges = std::thread::scope(|scope| {
        let first = scope.spawn(|| reserve(3));
        let second = scope.spawn(|| reserve(2));
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(ranges[0].1 - ranges[0].0 + 1, 3);
    assert_eq!(ranges[1].1 - ranges[1].0 + 1, 2);
    ranges.sort_unstable();
    assert_eq!(ranges[0].0, 1);
    assert_eq!(ranges[0].1 + 1, ranges[1].0);
    assert_eq!(ranges[1].1, 5);
    assert!(counter.advance_delivery_seq(key, 0).is_err());
    assert_eq!(counter.next_delivery_seq(key).unwrap(), 6);
}

/// One update with the stream positions the stores index by.
fn message(
    app_id: i64,
    user_id: i64,
    channel_id: Option<i64>,
    pts: i64,
    qts: i64,
) -> UpdateMessage {
    UpdateMessage {
        app_id,
        channel_id,
        user_id,
        device_id: 0,
        pts,
        qts,
        seq: 0,
        pts_count: 1,
        qts_count: i32::from(qts > 0),
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
        event_id: Some(format!("parity-{app_id}-{user_id}-{pts}-{qts}")),
        update: UkUpdate { kind: None },
    }
}

/// Stream positions of a message list, in returned order.
fn pts_of(messages: &[UpdateMessage]) -> Vec<i64> {
    messages.iter().map(|m| m.pts).collect()
}

/// pts/qts/seq counters start at 0, advance monotonically per partition and keep the deleted-pts
/// watermark separately; partitions never share a counter.
pub fn counters_contract(pts: &dyn PtsCounter, qts: &dyn QtsCounter, seq: &dyn SeqCounter) {
    let app_id = 71;
    let user = UpdatePartitionKey::User {
        app_id,
        user_id: unique_id(),
    };
    let other = UpdatePartitionKey::User {
        app_id,
        user_id: unique_id(),
    };
    let device = UpdatePartitionKey::Device {
        app_id,
        user_id: unique_id(),
        device_id: unique_id(),
    };

    assert_eq!(pts.current_pts(user).expect("current pts"), 0);
    assert_eq!(pts.next_pts(user).expect("next pts"), 1);
    assert_eq!(pts.advance_pts(user, 3).expect("advance pts"), 4);
    assert_eq!(pts.current_pts(user).expect("current pts after advance"), 4);
    assert_eq!(
        pts.current_pts(other).expect("other partition untouched"),
        0
    );
    assert!(
        pts.advance_pts(user, 0).is_err(),
        "pts_count must be positive"
    );
    assert_eq!(pts.get_deleted_pts(user).expect("deleted pts default"), 0);
    pts.set_deleted_pts(user, 2).expect("set deleted pts");
    assert_eq!(pts.get_deleted_pts(user).expect("deleted pts"), 2);
    assert_eq!(
        pts.current_pts(user)
            .expect("deleted watermark is separate"),
        4
    );

    assert_eq!(qts.current_qts(device).expect("current qts"), 0);
    assert_eq!(qts.advance_qts(device, 2).expect("advance qts"), 2);
    assert_eq!(qts.next_qts(device).expect("next qts"), 3);

    assert_eq!(seq.current_seq(device).expect("current seq"), 0);
    assert_eq!(seq.next_seq(device).expect("next seq"), 1);
    assert_eq!(seq.next_seq(device).expect("next seq again"), 2);
    seq.reset_seq(device).expect("reset seq");
    assert_eq!(seq.current_seq(device).expect("seq after reset"), 0);
}

/// PTS messages: append, list since, inclusive range, count, delete-before; partition-scoped.
pub fn pts_message_store_contract(store: &dyn PtsMessageStore) {
    let app_id = 72;
    let user_id = unique_id();
    let key = UpdatePartitionKey::User { app_id, user_id };
    let other = UpdatePartitionKey::User {
        app_id,
        user_id: unique_id(),
    };
    for pts in 1..=5 {
        store
            .append_pts_message(key, message(app_id, user_id, None, pts, 0))
            .expect("append pts message");
    }
    assert_eq!(store.count_pts(key).expect("count pts"), 5);
    assert_eq!(store.count_pts(other).expect("other partition empty"), 0);
    let since = store.list_pts_messages_since(key, 3).expect("list since");
    assert_eq!(
        pts_of(&since),
        vec![4, 5],
        "list_pts_messages_since is exclusive (pts > from) and ordered"
    );
    let range = store.get_pts_range(key, 2, 4).expect("pts range");
    assert_eq!(
        pts_of(&range),
        vec![2, 3, 4],
        "range is inclusive and ordered"
    );
    assert_eq!(range[0].user_id, user_id);
    assert_eq!(
        range[0].event_id.as_deref(),
        Some(format!("parity-{app_id}-{user_id}-2-0").as_str())
    );
    assert_eq!(store.delete_pts_before(key, 3).expect("delete before"), 2);
    assert_eq!(
        pts_of(&store.get_pts_range(key, 0, 10).expect("range after delete")),
        vec![3, 4, 5]
    );
    assert_eq!(store.delete_all_pts(key).expect("delete all"), 3);
    assert_eq!(store.count_pts(key).expect("count after delete all"), 0);
}

/// QTS messages: append and inclusive range per device partition; delete-before.
pub fn qts_message_store_contract(store: &dyn QtsMessageStore) {
    let app_id = 73;
    let user_id = unique_id();
    let key = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id: unique_id(),
    };
    for qts in 1..=4 {
        store
            .append_qts_message(key, message(app_id, user_id, None, 0, qts))
            .expect("append qts message");
    }
    let range = store.get_qts_range(key, 2, 3).expect("qts range");
    assert_eq!(range.iter().map(|m| m.qts).collect::<Vec<_>>(), vec![2, 3]);
    assert_eq!(store.count_qts(key).expect("count qts"), 4);
    assert_eq!(
        store.delete_qts_before(key, 3).expect("delete qts before"),
        2
    );
    assert_eq!(store.count_qts(key).expect("count qts after delete"), 2);
}

/// Channel messages: append and inclusive range per channel partition.
pub fn channel_message_store_contract(store: &dyn ChannelMessageStore) {
    let app_id = 74;
    let channel_id = unique_id();
    let key = UpdatePartitionKey::Channel { app_id, channel_id };
    for pts in 1..=3 {
        store
            .append_channel_message(key, message(app_id, 0, Some(channel_id), pts, 0))
            .expect("append channel message");
    }
    let range = store.get_channel_range(key, 1, 2).expect("channel range");
    assert_eq!(pts_of(&range), vec![1, 2]);
    assert_eq!(range[0].channel_id, Some(channel_id));
    assert_eq!(
        store.delete_all_channel(key).expect("delete all channel"),
        3
    );
}

/// Device push progress: default 0, monotonic advance (stale acks never regress), delete resets.
pub fn push_progress_contract(store: &dyn DevicePushProgress) {
    let key = UpdatePartitionKey::Device {
        app_id: 75,
        user_id: unique_id(),
        device_id: unique_id(),
    };
    assert_eq!(store.get_last_pushed_seq(key).expect("default progress"), 0);
    assert_eq!(store.advance_last_pushed_seq(key, 10).expect("advance"), 10);
    assert_eq!(
        store.advance_last_pushed_seq(key, 9).expect("stale ack"),
        10
    );
    assert_eq!(store.get_last_pushed_seq(key).expect("progress"), 10);
    store.delete_progress(key).expect("delete progress");
    assert_eq!(
        store
            .get_last_pushed_seq(key)
            .expect("progress after delete"),
        0
    );
}

/// Delivery msg-id map: put/get round trip, scoped by (app, user, device, msg), delete.
pub fn delivery_msg_id_map_contract(store: &dyn DeliveryMsgIdMapStore) {
    let mapping = DeliveryMsgIdMapping {
        app_id: 76,
        user_id: unique_id(),
        device_id: unique_id(),
        msg_id: unique_id(),
        delivery_seq: 42,
        created_at: 1_700_000_000,
        expires_at: 4_000_000_000,
    };
    store.put_mapping(mapping).expect("put mapping");
    assert_eq!(
        store
            .get_mapping(
                mapping.app_id,
                mapping.user_id,
                mapping.device_id,
                mapping.msg_id
            )
            .expect("get mapping"),
        Some(mapping)
    );
    assert_eq!(
        store
            .get_mapping(
                mapping.app_id,
                mapping.user_id,
                mapping.device_id.wrapping_add(1),
                mapping.msg_id
            )
            .expect("other device"),
        None
    );
    store
        .delete_mapping(
            mapping.app_id,
            mapping.user_id,
            mapping.device_id,
            mapping.msg_id,
        )
        .expect("delete mapping");
    assert_eq!(
        store
            .get_mapping(
                mapping.app_id,
                mapping.user_id,
                mapping.device_id,
                mapping.msg_id
            )
            .expect("get after delete"),
        None
    );
}

pub const DELIVERY_RECEIPT_APP_ID: i64 = 76;

/// Persist exact frame coverage and remove only the receipt's positions.
pub fn delivery_receipt_range_contract(
    receipts: &dyn DeliveryMsgIdMapStore,
    queue: &dyn SeqQueueStore,
) {
    let mapping = DeliveryMsgIdMapping {
        app_id: DELIVERY_RECEIPT_APP_ID,
        user_id: unique_id(),
        device_id: unique_id(),
        msg_id: unique_id(),
        delivery_seq: 42,
        created_at: 1_700_000_000,
        expires_at: 4_000_000_000,
    };
    let lookup = || {
        receipts
            .get_receipt(
                mapping.app_id,
                mapping.user_id,
                mapping.device_id,
                mapping.msg_id,
            )
            .unwrap()
    };
    receipts.put_mapping(mapping).unwrap();
    assert_eq!(lookup(), Some(mapping.into()));
    let receipt = DeliveryMsgIdReceipt {
        mapping,
        delivery_seq_start: Some(41),
    };
    receipts.put_receipt(receipt).unwrap();
    assert_eq!(lookup(), Some(receipt));

    let key = UpdatePartitionKey::Device {
        app_id: mapping.app_id,
        user_id: mapping.user_id,
        device_id: mapping.device_id,
    };
    for position in 40..=43 {
        let mut row = message(mapping.app_id, mapping.user_id, None, 0, 0);
        row.device_id = mapping.device_id;
        row.target_device_id = Some(mapping.device_id);
        row.seq = position + 100;
        row.delivery_seq = Some(position);
        row.event_id = Some(format!("receipt-{}-{position}", mapping.msg_id));
        queue.enqueue(key, row).unwrap();
    }
    assert_eq!(queue.delete_delivery_range(key, 41..=42).unwrap(), 2);
    assert_eq!(queue.delete_delivery_range(key, 41..=42).unwrap(), 0);
    assert_eq!(
        queue
            .get_after(key, 0, 4)
            .unwrap()
            .iter()
            .map(|row| row.delivery_seq.unwrap())
            .collect::<Vec<_>>(),
        [40, 43]
    );
}
