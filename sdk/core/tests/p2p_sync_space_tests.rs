// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use mp_sdk_core::p2p::{
    MemoryP2pStorage, P2pSyncItem, P2pSyncItemKind, P2pSyncItemStatus, P2pSyncSpace,
};

#[tokio::test]
async fn memory_sync_space_supports_crud_and_versioned_pull() {
    let storage = MemoryP2pStorage::new(7);
    let space = sync_space("space-a", "Clipboard", 10);

    storage
        .upsert_sync_space(space.clone())
        .await
        .expect("create sync space");
    assert_eq!(
        storage
            .list_sync_spaces(42)
            .await
            .expect("list sync spaces"),
        vec![space]
    );

    let text = sync_item("space-a", "item-text", P2pSyncItemKind::Text, 1, 20);
    let html = sync_item("space-a", "item-html", P2pSyncItemKind::Html, 2, 30);
    storage
        .upsert_sync_item(html.clone())
        .await
        .expect("push html item");
    storage
        .upsert_sync_item(text.clone())
        .await
        .expect("push text item");

    assert_eq!(
        storage
            .pull_sync_items(42, "space-a", 0, 0)
            .await
            .expect("pull all items"),
        vec![text.clone(), html.clone()]
    );
    assert_eq!(
        storage
            .pull_sync_items(42, "space-a", 1, 1)
            .await
            .expect("pull one item after version"),
        vec![html]
    );

    let deleted = storage
        .delete_sync_item(42, "space-a", "item-text", 40)
        .await
        .expect("delete item")
        .expect("deleted item");
    assert_eq!(deleted.status, P2pSyncItemStatus::Deleted);
    assert_eq!(deleted.version, 2);

    assert_eq!(
        storage
            .clear_sync_space(42, "space-a")
            .await
            .expect("clear sync space"),
        2
    );
    assert!(storage
        .pull_sync_items(42, "space-a", 0, 0)
        .await
        .expect("pull after clear")
        .is_empty());
    assert!(storage
        .delete_sync_space(42, "space-a")
        .await
        .expect("delete sync space"));
    assert!(storage
        .list_sync_spaces(42)
        .await
        .expect("list after delete")
        .is_empty());
}

#[tokio::test]
async fn memory_sync_space_rejects_invalid_or_missing_space_items() {
    let storage = MemoryP2pStorage::new(7);

    assert!(storage
        .upsert_sync_item(sync_item("missing", "item-a", P2pSyncItemKind::Text, 1, 10))
        .await
        .is_err());

    storage
        .upsert_sync_space(sync_space("space-a", "Files", 20))
        .await
        .expect("create sync space");
    let mut invalid = sync_item("space-a", "", P2pSyncItemKind::File, 1, 30);
    assert!(storage.upsert_sync_item(invalid.clone()).await.is_err());

    invalid.item_id = "item-file".to_string();
    invalid.version = 0;
    assert!(storage.upsert_sync_item(invalid).await.is_err());
}

#[test]
fn sync_item_kinds_cover_required_payload_types() {
    let kinds = [
        P2pSyncItemKind::Text,
        P2pSyncItemKind::Html,
        P2pSyncItemKind::Rtf,
        P2pSyncItemKind::Image,
        P2pSyncItemKind::File,
        P2pSyncItemKind::FileList,
        P2pSyncItemKind::CustomBytes,
    ];

    assert_eq!(kinds.len(), 7);
}

fn sync_space(space_id: &str, name: &str, updated_at: u64) -> P2pSyncSpace {
    P2pSyncSpace {
        app_id: 7,
        account_id: 42,
        space_id: space_id.to_string(),
        name: name.to_string(),
        version: updated_at,
        created_at: updated_at,
        updated_at,
    }
}

fn sync_item(
    space_id: &str,
    item_id: &str,
    kind: P2pSyncItemKind,
    version: u64,
    updated_at: u64,
) -> P2pSyncItem {
    P2pSyncItem {
        app_id: 7,
        account_id: 42,
        space_id: space_id.to_string(),
        item_id: item_id.to_string(),
        kind,
        status: P2pSyncItemStatus::Pending,
        content_type: match kind {
            P2pSyncItemKind::Text => "text/plain",
            P2pSyncItemKind::Html => "text/html",
            P2pSyncItemKind::Rtf => "application/rtf",
            P2pSyncItemKind::Image => "image/png",
            P2pSyncItemKind::File => "application/octet-stream",
            P2pSyncItemKind::FileList => "application/vnd.mp.file-list+json",
            P2pSyncItemKind::CustomBytes => "application/octet-stream",
        }
        .to_string(),
        encrypted_payload: format!("encrypted-{item_id}").into_bytes(),
        file_refs: Vec::new(),
        version,
        source_device_id: 1001,
        target_device_ids: vec![1002, 1003],
        created_at: updated_at,
        updated_at,
    }
}
