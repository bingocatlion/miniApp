//! Unit tests for `file` (moved out of the inline `mod wasm_tests` in `file.rs`; Phase 2 refactor, no behavior change).

use super::*;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

fn unique_wasm_db_name(prefix: &str) -> String {
    format!("{}_{}", prefix, uuid::Uuid::new_v4())
}

fn sample_record(file_id: &str) -> MediaFileCacheRecord {
    let now = chrono::Utc::now().timestamp();
    MediaFileCacheRecord {
        file_id: file_id.to_string(),
        server_file_id: Some(file_id.to_string()),
        bucket: "default".to_string(),
        domain: "im".to_string(),
        scene_key: Some("dialog:wasm-indexeddb".to_string()),
        mime_type: Some("application/octet-stream".to_string()),
        md5: Some("d41d8cd98f00b204e9800998ecf8427e".to_string()),
        encrypt_type: 0,
        encryption_key: None,
        content_type: Some(0),
        file_size: 4,
        local_path: format!("wasm://cache/{}", file_id),
        status: "completed".to_string(),
        source: "download".to_string(),
        created_at: now,
        updated_at: now,
        last_accessed_at: now,
        ..MediaFileCacheRecord::default()
    }
}

async fn create_manager_with_indexeddb(db_name: &str) -> FileManager {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("create auth manager");
    let client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("create file client");

    FileManager::new_with_storage_options(
        client,
        None,
        Some(crate::storage::StorageBackend::IndexedDb {
            database_name: db_name.to_string(),
        }),
    )
    .await
    .expect("create file manager")
}

#[wasm_bindgen_test::wasm_bindgen_test]
async fn test_indexeddb_blob_store_persists_across_reopen() {
    let db_name = unique_wasm_db_name("uak_file_blob_store_persist");
    let key = "__wasm_blob_store_key";
    let payload = b"hello wasm blob store".to_vec();

    let store1 = WasmIndexedDbBlobStore::new(&db_name)
        .await
        .expect("create first store");
    store1.store_blob(key, &payload).await.expect("store blob");
    drop(store1);

    let store2 = WasmIndexedDbBlobStore::new(&db_name)
        .await
        .expect("create second store");
    let loaded = store2
        .load_blob(key)
        .await
        .expect("load blob")
        .expect("blob should exist");
    assert_eq!(loaded, payload);

    store2.delete_blob(key).await.expect("delete blob");
}

#[wasm_bindgen_test::wasm_bindgen_test]
async fn test_file_manager_indexeddb_cache_persists_across_reinit() {
    let db_name = unique_wasm_db_name("uak_file_manager_indexeddb_persist");
    let file_id = "fid_wasm_persist_1";
    let payload = Bytes::from_static(b"wasm");
    let record = sample_record(file_id);

    let manager1 = create_manager_with_indexeddb(&db_name).await;
    manager1.upsert_wasm_cache_entry(record.clone()).await;
    manager1
        .upsert_wasm_cache_payload(file_id, payload.clone())
        .await;
    drop(manager1);

    let manager2 = create_manager_with_indexeddb(&db_name).await;
    let loaded_record = manager2
        .get_wasm_cache_entry(file_id)
        .await
        .expect("metadata should persist");
    assert_eq!(loaded_record.file_id, record.file_id);
    assert_eq!(loaded_record.bucket, record.bucket);
    assert_eq!(loaded_record.mime_type, record.mime_type);

    let loaded_payload = manager2
        .get_wasm_cache_payload(file_id)
        .await
        .expect("payload should persist");
    assert_eq!(loaded_payload, payload);

    manager2.remove_wasm_cache_entry(file_id).await;
}

/// Preparing an upload digest lets the browser service an already queued task.
#[wasm_bindgen_test::wasm_bindgen_test]
async fn should_yield_to_the_browser_while_hashing_an_upload() {
    let bytes = vec![42_u8; 3 * 1024 * 1024 + 73];
    let expected = format!("{:x}", md5::compute(&bytes));
    let browser_ran = std::cell::Cell::new(false);
    let browser_tick = gloo_timers::future::TimeoutFuture::new(0);
    futures::join!(
        async {
            let actual = upload_content_md5(&bytes).await;
            assert!(
                browser_ran.get(),
                "upload digest occupied the browser until completion"
            );
            assert_eq!(actual, expected);
        },
        async {
            browser_tick.await;
            browser_ran.set(true);
        },
    );
}
