#![cfg(feature = "redis-cache")]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use im_protocol::protocol::UkUpdate;
use mp_server::updates::backends::redis_seq_queue::RedisSeqQueueStore;
use mp_server::updates::traits::seq_queue::SeqQueueStore;
use mp_server::updates::types::{UpdateMessage, UpdatePartitionKey};

fn redis_url() -> Option<String> {
    match std::env::var("UPDATES_REDIS_URL") {
        Ok(value) if !value.trim().is_empty() => Some(value),
        _ => {
            eprintln!("skip real redis lifecycle test: UPDATES_REDIS_URL is not set");
            None
        }
    }
}

fn unique_prefix(test_name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_nanos();
    format!("updates:test:{test_name}:{nanos}")
}

fn device_key() -> UpdatePartitionKey {
    UpdatePartitionKey::Device {
        app_id: 9,
        user_id: 42,
        device_id: 7,
    }
}

fn message(seq: i64) -> UpdateMessage {
    UpdateMessage {
        app_id: 9,
        channel_id: None,
        user_id: 42,
        device_id: 7,
        pts: 0,
        qts: 0,
        seq,
        pts_count: 0,
        qts_count: 0,
        target_device_id: Some(7),
        account_seq: Some(11),
        delivery_seq: Some(seq),
        event_id: None,
        update: UkUpdate { kind: None },
    }
}

fn store_for(test_name: &str) -> Option<(RedisSeqQueueStore, UpdatePartitionKey)> {
    let url = redis_url()?;
    let store = RedisSeqQueueStore::new(&url, unique_prefix(test_name), Duration::from_secs(60))
        .expect("create redis seq queue store");
    Some((store, device_key()))
}

fn redis_ttl(redis_url: &str, key: &str) -> i64 {
    let client =
        mp_infra::redis_state::RedisStateClient::open(redis_url).expect("create redis client");
    let mut conn = client.connect().expect("connect redis");
    conn.ttl(key).expect("read redis ttl")
}

fn queue_key(prefix: &str, key: UpdatePartitionKey) -> String {
    format!("{}:{}:seq_queue", prefix, key.to_db_key())
}

#[test]
fn redis_seq_queue_persist_removes_ttl() {
    let Some(url) = redis_url() else {
        return;
    };
    let prefix = unique_prefix("persist_removes_ttl");
    let store = RedisSeqQueueStore::new(&url, &prefix, Duration::from_secs(60))
        .expect("create redis seq queue store");
    let key = device_key();
    let redis_key = queue_key(&prefix, key);

    store.enqueue(key, message(1)).expect("enqueue");
    let before = redis_ttl(&url, &redis_key);
    assert!(before > 0, "expected ttl after enqueue, got {before}");

    store.persist(key).expect("persist");
    let after = redis_ttl(&url, &redis_key);
    assert_eq!(after, -1, "expected persist to remove ttl");
    assert_eq!(store.get_after(key, 0, 10).expect("get_after").len(), 1);

    store.delete_all(key).expect("cleanup");
}

#[test]
fn redis_seq_queue_delete_before_removes_acknowledged_items() {
    let Some((store, key)) = store_for("delete_before") else {
        return;
    };

    store.enqueue(key, message(1)).expect("enqueue 1");
    store.enqueue(key, message(2)).expect("enqueue 2");
    store.enqueue(key, message(3)).expect("enqueue 3");

    assert_eq!(store.delete_before(key, 3).expect("delete_before"), 2);
    let remaining = store.get_after(key, 0, 10).expect("get_after");
    let seqs: Vec<i64> = remaining.into_iter().map(|message| message.seq).collect();
    assert_eq!(seqs, vec![3]);

    store.delete_all(key).expect("cleanup");
}

/// Exact transport ACKs preserve positions that share a rounded Redis score.
#[test]
fn redis_receipt_range_uses_the_full_integer_position() {
    let Some((store, key)) = store_for("receipt_range") else {
        return;
    };
    let first = 1_i64 << 53;
    store.enqueue(key, message(first)).unwrap();
    store.enqueue(key, message(first + 1)).unwrap();
    assert_eq!(
        store
            .delete_delivery_range(key, first + 1..=first + 1)
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .delete_delivery_range(key, first + 1..=first + 1)
            .unwrap(),
        0
    );
    let remaining = store.get_after(key, 0, 10).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].delivery_seq, Some(first));
    store.delete_all(key).unwrap();
}

#[test]
fn redis_seq_queue_delete_all_clears_device_queue() {
    let Some((store, key)) = store_for("delete_all") else {
        return;
    };

    store.enqueue(key, message(1)).expect("enqueue 1");
    store.enqueue(key, message(2)).expect("enqueue 2");

    assert!(store.exists(key).expect("exists before delete_all"));
    assert_eq!(store.count(key).expect("count before delete_all"), 2);
    assert_eq!(store.delete_all(key).expect("delete_all"), 1);
    assert_eq!(store.count(key).expect("count after delete_all"), 0);
    assert!(!store.exists(key).expect("exists after delete_all"));
}

#[test]
fn redis_seq_queue_get_after_keeps_four_layer_fields_in_real_redis() {
    let Some((store, key)) = store_for("four_layer_fields") else {
        return;
    };
    let mut item = message(13);
    item.pts_count = 3;
    item.qts_count = 0;
    item.target_device_id = Some(7);
    item.account_seq = Some(11);
    item.delivery_seq = Some(13);
    item.event_id = Some("redis-runtime-event-13".to_string());

    store.enqueue(key, item.clone()).expect("enqueue");
    let persisted = store
        .get_after(key, 0, 10)
        .expect("get_after")
        .pop()
        .expect("persisted message");

    assert_eq!(persisted.pts_count, item.pts_count);
    assert_eq!(persisted.qts_count, item.qts_count);
    assert_eq!(persisted.target_device_id, item.target_device_id);
    assert_eq!(persisted.account_seq, item.account_seq);
    assert_eq!(persisted.delivery_seq, item.delivery_seq);
    assert_eq!(persisted.event_id, item.event_id);

    store.delete_all(key).expect("cleanup");
}
