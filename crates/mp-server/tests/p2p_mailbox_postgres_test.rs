#![cfg(feature = "diesel-backend")]

use diesel::r2d2::{ConnectionManager, Pool};
use mp_server::db::DbConnection;
use mp_server::p2p::mailbox::{
    DieselP2pMailboxStore, P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxStore,
};
use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

fn postgres_pool() -> Option<mp_server::db::DbPool> {
    let database_url = match env::var("DATABASE_URL") {
        Ok(value) => value,
        Err(_) if env::var("P2P_MAILBOX_POSTGRES_REQUIRED").as_deref() == Ok("1") => {
            panic!("DATABASE_URL must be set when P2P_MAILBOX_POSTGRES_REQUIRED=1")
        }
        Err(_) => return None,
    };
    let manager = ConnectionManager::<DbConnection>::new(database_url);
    Some(
        Pool::builder()
            .max_size(2)
            .build(manager)
            .expect("build postgres pool"),
    )
}

fn unique_app_id() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_millis() as i64;
    710_000_000 + (millis % 10_000_000) + i64::from(std::process::id() % 10_000)
}

fn mailbox_item(
    app_id: i64,
    item_id: &str,
    target_device_id: i64,
    created_at: i64,
) -> P2pMailboxItem {
    P2pMailboxItem {
        app_id,
        item_id: item_id.to_string(),
        sender_account_id: 1,
        sender_device_id: 11,
        target_account_id: 42,
        target_device_id,
        payload_type: 1,
        encrypted_payload: b"postgres-ciphertext".to_vec(),
        encrypted_file_refs: vec!["postgres-file-ref".to_string()],
        size_bytes: 10,
        route: 3,
        delivery_state: 1,
        trace_id: format!("postgres-trace-{item_id}"),
        created_at,
        expires_at: created_at + 1_000,
    }
}

#[tokio::test]
async fn p2p_mailbox_postgres_persists_upserts_and_deletes_by_device() {
    let Some(pool) = postgres_pool() else {
        eprintln!("skipping postgres mailbox test: DATABASE_URL not set");
        return;
    };
    let store = DieselP2pMailboxStore::new(pool).expect("create postgres mailbox store");
    let app_id = unique_app_id();

    let first = mailbox_item(app_id, "postgres-item-1", 1001, 10);
    let second = mailbox_item(app_id, "postgres-item-2", 1002, 11);
    store
        .put_batch(vec![first.clone(), second.clone()])
        .await
        .expect("put mailbox batch");

    let pulled = store
        .pull(P2pMailboxPullQuery {
            app_id,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            now_ms: 20,
        })
        .await
        .expect("pull mailbox");

    assert_eq!(pulled, vec![first.clone()]);
    assert_eq!(
        store.get_state(app_id, 42, 1001).await.unwrap().item_count,
        1
    );
    assert_eq!(
        store.get_state(app_id, 42, 1002).await.unwrap().item_count,
        1
    );

    let existing = store
        .existing_item_ids(
            app_id,
            42,
            1001,
            vec![first.item_id.clone(), "missing".to_string()],
        )
        .await
        .expect("existing ids");
    assert_eq!(existing, vec![first.item_id.clone()]);

    let mut upserted = first.clone();
    upserted.encrypted_payload = b"postgres-new-ciphertext".to_vec();
    upserted.size_bytes = 23;
    store
        .put_batch(vec![upserted.clone()])
        .await
        .expect("upsert mailbox item");

    let pulled_after_upsert = store
        .pull(P2pMailboxPullQuery {
            app_id,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            now_ms: 20,
        })
        .await
        .expect("pull upserted mailbox");
    assert_eq!(pulled_after_upsert.len(), 1);
    assert_eq!(
        pulled_after_upsert[0].encrypted_payload,
        b"postgres-new-ciphertext".to_vec()
    );
    assert_eq!(
        store
            .get_state(app_id, 42, 1001)
            .await
            .unwrap()
            .total_size_bytes,
        23
    );

    let deleted = store
        .ack_delete(app_id, 42, 1001, vec![first.item_id.clone()])
        .await
        .expect("ack delete");
    assert_eq!(deleted, 1);
    assert_eq!(
        store
            .ack_delete(app_id, 42, 1001, vec![first.item_id.clone()])
            .await
            .expect("idempotent ack delete"),
        0
    );

    let pulled_after_delete = store
        .pull(P2pMailboxPullQuery {
            app_id,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            now_ms: 20,
        })
        .await
        .expect("pull after delete");
    assert!(pulled_after_delete.is_empty());

    assert_eq!(
        store
            .clear_expired_for_app(app_id, second.expires_at)
            .await
            .expect("clear expired for app"),
        1
    );
    assert_eq!(
        store.get_state(app_id, 42, 1002).await.unwrap().item_count,
        0
    );
}
