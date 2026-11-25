use mp_server::p2p::mailbox::{
    MemoryP2pMailboxStore, P2pMailboxCleanupService, P2pMailboxError, P2pMailboxItem,
    P2pMailboxQuotaPolicy, P2pMailboxQuotaService, P2pMailboxStore,
};

fn mailbox_item(item_id: &str, target_device_id: i64, size_bytes: u64) -> P2pMailboxItem {
    P2pMailboxItem {
        app_id: 7,
        item_id: item_id.to_string(),
        sender_account_id: 1,
        sender_device_id: 11,
        target_account_id: 42,
        target_device_id,
        payload_type: 1,
        encrypted_payload: vec![1; size_bytes as usize],
        encrypted_file_refs: Vec::new(),
        size_bytes,
        route: 3,
        delivery_state: 1,
        trace_id: format!("trace-{item_id}"),
        created_at: 10,
        expires_at: 1_000,
    }
}

#[tokio::test]
async fn p2p_mailbox_quota_rejects_items_over_single_item_limit() {
    let store = MemoryP2pMailboxStore::default();
    let quota = P2pMailboxQuotaService::new(
        store,
        P2pMailboxQuotaPolicy {
            max_account_bytes: 1_000,
            max_device_bytes: 1_000,
            max_item_bytes: 100,
            max_file_ref_bytes: 100,
        },
    );

    let err = quota
        .check_put_batch(&[mailbox_item("too-large", 1001, 101)])
        .await
        .expect_err("oversized item should be rejected");

    assert!(err.to_string().contains("single item"));
}

#[tokio::test]
async fn p2p_mailbox_quota_rejects_device_and_account_overage() {
    let store = MemoryP2pMailboxStore::default();
    store
        .put_batch(vec![mailbox_item("existing", 1001, 80)])
        .await
        .expect("seed mailbox");
    let quota = P2pMailboxQuotaService::new(
        store.clone(),
        P2pMailboxQuotaPolicy {
            max_account_bytes: 150,
            max_device_bytes: 100,
            max_item_bytes: 100,
            max_file_ref_bytes: 100,
        },
    );

    let device_err = quota
        .check_put_batch(&[mailbox_item("device-over", 1001, 30)])
        .await
        .expect_err("device over quota should fail");
    assert!(device_err.to_string().contains("device quota"));

    let account_err = quota
        .check_put_batch(&[mailbox_item("account-over", 1002, 80)])
        .await
        .expect_err("account over quota should fail");
    assert!(account_err.to_string().contains("account quota"));
}

/// Rejects a complete in-memory batch when one device would exceed the shared account quota.
#[tokio::test]
async fn p2p_mailbox_memory_rejects_over_quota_batch_atomically() {
    let store = MemoryP2pMailboxStore::default();
    let mut existing = mailbox_item("existing", 1001, 1);
    existing.size_bytes = 100 * 1024 * 1024 - 10;
    store.put_batch(vec![existing]).await.unwrap();
    let mut other_app = mailbox_item("other-app", 1001, 2);
    other_app.app_id = 8;
    let result = store
        .put_batch(vec![other_app, mailbox_item("excess", 1002, 11)])
        .await;
    assert!(matches!(result, Err(P2pMailboxError::QuotaExceeded(_))));
    assert_eq!(store.get_state(8, 42, 1001).await.unwrap().item_count, 0);
    assert_eq!(store.get_state(7, 42, 1002).await.unwrap().item_count, 0);
}

#[tokio::test]
async fn p2p_mailbox_cleanup_service_removes_expired_items() {
    let store = MemoryP2pMailboxStore::default();
    let mut expired = mailbox_item("expired", 1001, 10);
    expired.expires_at = 100;
    let live = mailbox_item("live", 1001, 10);
    store
        .put_batch(vec![expired, live])
        .await
        .expect("seed mailbox");
    let cleanup = P2pMailboxCleanupService::new(store.clone());

    let removed = cleanup.clear_expired(200).await.expect("cleanup expired");

    assert_eq!(removed, 1);
    assert_eq!(store.get_state(7, 42, 1001).await.unwrap().item_count, 1);
}
