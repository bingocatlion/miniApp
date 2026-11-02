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
