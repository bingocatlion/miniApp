use mp_server::p2p::mailbox::{
    MemoryP2pMailboxStore, P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxService, P2pMailboxStore,
};

fn mailbox_item(item_id: &str, target_device_id: i64, created_at: i64) -> P2pMailboxItem {
    P2pMailboxItem {
        app_id: 7,
        item_id: item_id.to_string(),
        sender_account_id: 1,
        sender_device_id: 11,
        target_account_id: 42,
        target_device_id,
        payload_type: 1,
        encrypted_payload: b"ciphertext".to_vec(),
        encrypted_file_refs: vec!["file-ref-1".to_string()],
        size_bytes: 10,
        route: 3,
        delivery_state: 1,
        trace_id: format!("trace-{item_id}"),
        created_at,
        expires_at: created_at + 1_000,
    }
}

#[tokio::test]
async fn p2p_mailbox_memory_put_pull_and_ack_delete_are_scoped_by_device() {
    let store = MemoryP2pMailboxStore::default();
    let service = P2pMailboxService::new(store.clone());
    let first = mailbox_item("item-1", 1001, 10);
    let second = mailbox_item("item-2", 1002, 11);

    service
        .put_batch(vec![first.clone(), second.clone()])
        .await
        .expect("put mailbox batch");

    let pulled = service
        .pull(P2pMailboxPullQuery {
            app_id: 7,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            include_call_state: true,
            now_ms: 20,
        })
        .await
        .expect("pull mailbox");

    assert_eq!(pulled, vec![first.clone()]);
    assert_eq!(service.get_state(7, 42, 1001).await.unwrap().item_count, 1);

    service
        .ack_delete(7, 42, 1001, vec![first.item_id.clone()])
        .await
        .expect("ack delete once");
    service
        .ack_delete(7, 42, 1001, vec![first.item_id.clone()])
        .await
        .expect("ack delete twice is idempotent");

    assert!(service
        .pull(P2pMailboxPullQuery {
            app_id: 7,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            include_call_state: true,
            now_ms: 20,
        })
        .await
        .unwrap()
        .is_empty());
    assert_eq!(service.get_state(7, 42, 1002).await.unwrap().item_count, 1);
}

#[tokio::test]
async fn p2p_mailbox_memory_clear_expired_removes_only_expired_items() {
    let store = MemoryP2pMailboxStore::default();
    let mut expired = mailbox_item("expired", 1001, 10);
    expired.expires_at = 100;
    let mut live = mailbox_item("live", 1001, 500);
    live.expires_at = 1_500;

    store
        .put_batch(vec![expired, live])
        .await
        .expect("put items");

    let removed = store.clear_expired(200).await.expect("clear expired");

    assert_eq!(removed, 1);
    let pulled = store
        .pull(P2pMailboxPullQuery {
            app_id: 7,
            target_account_id: 42,
            target_device_id: 1001,
            limit: 10,
            include_call_state: true,
            now_ms: 200,
        })
        .await
        .expect("pull live items");
    assert_eq!(pulled.len(), 1);
    assert_eq!(pulled[0].item_id, "live");
}
