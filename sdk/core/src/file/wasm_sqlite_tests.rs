//! Unit tests for `file` (moved out of the inline `mod wasm_sqlite_tests` in `file.rs`; Phase 2 refactor, no behavior change).

use super::*;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

fn unique_wasm_db_name(prefix: &str) -> String {
    format!("{}_{}.db", prefix, uuid::Uuid::new_v4())
}

fn sample_record(file_id: &str) -> MediaFileCacheRecord {
    let now = chrono::Utc::now().timestamp();
    MediaFileCacheRecord {
        file_id: file_id.to_string(),
        server_file_id: Some(file_id.to_string()),
        bucket: "default".to_string(),
        domain: "im".to_string(),
        scene_key: Some("dialog:wasm-sqlite".to_string()),
        mime_type: Some("application/octet-stream".to_string()),
        md5: Some("d41d8cd98f00b204e9800998ecf8427e".to_string()),
        encrypt_type: 0,
        encryption_key: None,
        content_type: Some(0),
        file_size: 6,
        local_path: format!("wasm://cache/{}", file_id),
        status: "completed".to_string(),
        source: "download".to_string(),
        created_at: now,
        updated_at: now,
        last_accessed_at: now,
        ..MediaFileCacheRecord::default()
    }
}

async fn create_manager_with_sqlite(db_name: &str) -> FileManager {
    let auth = AuthManager::new("https://api.example.com".to_string())
        .await
        .expect("create auth manager");
    let client = FileClient::new("https://api.example.com".to_string(), auth)
        .await
        .expect("create file client");

    FileManager::new_with_storage_options(
        client,
        None,
        Some(crate::storage::StorageBackend::SqliteWasm {
            database_name: db_name.to_string(),
        }),
    )
    .await
    .expect("create file manager")
}

#[wasm_bindgen_test::wasm_bindgen_test]
async fn test_file_manager_sqlite_wasm_cache_persists_across_reinit() {
    let db_name = unique_wasm_db_name("uak_file_manager_sqlite_wasm_persist");
    let file_id = "fid_wasm_sqlite_persist_1";
    let payload = Bytes::from_static(b"sqlite");
    let record = sample_record(file_id);

    let manager1 = create_manager_with_sqlite(&db_name).await;
    manager1.upsert_wasm_cache_entry(record.clone()).await;
    manager1
        .upsert_wasm_cache_payload(file_id, payload.clone())
        .await;
    drop(manager1);

    let manager2 = create_manager_with_sqlite(&db_name).await;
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

/// Both halves of a multi-chunk cache round trip let previously queued browser tasks run.
#[wasm_bindgen_test::wasm_bindgen_test]
async fn should_yield_between_wasm_sqlite_payload_chunks() {
    let database = unique_wasm_db_name("mp_file_manager_sqlite_chunked");
    let manager = create_manager_with_sqlite(&database).await;
    let file_id = "large-file";
    let payload = Bytes::from(
        (0..3 * 1024 * 1024 + 73)
            .map(|offset| (offset % 251) as u8)
            .collect::<Vec<_>>(),
    );
    let write_tick = gloo_timers::future::TimeoutFuture::new(0);
    let wrote_during_tick = std::cell::Cell::new(false);
    futures::join!(
        async {
            manager
                .upsert_wasm_cache_payload(file_id, payload.clone())
                .await;
            assert!(
                wrote_during_tick.get(),
                "SQLite cache write occupied the browser until completion"
            );
        },
        async {
            write_tick.await;
            wrote_during_tick.set(true);
        },
    );

    let reader = create_manager_with_sqlite(&database).await;
    let read_tick = gloo_timers::future::TimeoutFuture::new(0);
    let read_during_tick = std::cell::Cell::new(false);
    futures::join!(
        async {
            let loaded = reader.get_wasm_cache_payload(file_id).await.unwrap();
            assert!(
                read_during_tick.get(),
                "SQLite cache read occupied the browser until completion"
            );
            assert_eq!(loaded, payload);
        },
        async {
            read_tick.await;
            read_during_tick.set(true);
        },
    );
}

/// A cache written before partitioned SQLite bodies can be read and deleted through FileManager.
#[wasm_bindgen_test::wasm_bindgen_test]
async fn should_read_and_remove_legacy_wasm_sqlite_payload() {
    let database = unique_wasm_db_name("mp_file_manager_sqlite_legacy");
    let file_id = "legacy";
    let legacy_key = format!("{WASM_MEDIA_CACHE_PAYLOAD_PREFIX}:{file_id}");
    let payload = vec![43; 2 * 1024 * 1024 + 7];
    let legacy = crate::storage_legacy::WasmStorage::new(&database)
        .await
        .unwrap();
    legacy
        .store_session_data(&legacy_key, &payload)
        .await
        .unwrap();
    let manager = create_manager_with_sqlite(&database).await;
    let tick = gloo_timers::future::TimeoutFuture::new(0);
    let observed = std::cell::Cell::new(false);
    futures::join!(
        async {
            let actual = manager.get_wasm_cache_payload(file_id).await.unwrap();
            assert!(observed.get(), "large legacy blob reads must yield");
            assert_eq!(actual.as_ref(), payload);
        },
        async {
            tick.await;
            observed.set(true);
        },
    );
    manager.remove_wasm_cache_entry(file_id).await;
    assert!(manager.get_wasm_cache_payload(file_id).await.is_none());
    assert!(legacy
        .load_session_data(&legacy_key)
        .await
        .unwrap()
        .is_none());
}

/// Reads hold a complete generation even if a different cache connection replaces it.
#[wasm_bindgen_test::wasm_bindgen_test]
async fn should_keep_a_consistent_wasm_sqlite_payload_during_replacement() {
    let database = unique_wasm_db_name("mp_file_manager_sqlite_replacement");
    let first = create_manager_with_sqlite(&database).await;
    let second = create_manager_with_sqlite(&database).await;
    let file_id = "shared";
    let original = Bytes::from(vec![24; 2 * 1024 * 1024 + 7]);
    let replacement = Bytes::from(vec![79; 1024 * 1024 + 17]);
    first
        .upsert_wasm_cache_payload(file_id, original.clone())
        .await;

    // Poll to the first chunk boundary, then drop the unfinished write.
    {
        let mut write =
            std::pin::pin!(second.upsert_wasm_cache_payload(file_id, replacement.clone()));
        assert!(futures::poll!(write.as_mut()).is_pending());
    }
    assert_eq!(
        first.get_wasm_cache_payload(file_id).await.unwrap(),
        original
    );

    let mut read = std::pin::pin!(first.get_wasm_cache_payload(file_id));
    assert!(futures::poll!(read.as_mut()).is_pending());
    let mut write = std::pin::pin!(second.upsert_wasm_cache_payload(file_id, replacement.clone()));
    assert!(futures::poll!(write.as_mut()).is_pending());
    let (snapshot, ()) = futures::join!(read, write);
    assert_eq!(snapshot.unwrap(), original);
    assert_eq!(
        first.get_wasm_cache_payload(file_id).await.unwrap(),
        replacement
    );

    futures::join!(
        first.upsert_wasm_cache_payload("other-file", original),
        second.upsert_wasm_cache_payload("third-file", replacement),
    );
    let registry = first.wasm_load_registry().await;
    assert!(registry.iter().any(|key| key == file_id));
    assert!(registry.iter().any(|key| key == "other-file"));
    assert!(registry.iter().any(|key| key == "third-file"));
}
