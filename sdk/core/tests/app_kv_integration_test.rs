#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

use mp_sdk_core::{updates, SdkClient, SdkConfig, StorageBackend};
use tempfile::tempdir;

#[tokio::test]
async fn test_app_kv_rusqlite_backend_roundtrip_and_ttl() {
    let dir = tempdir().expect("create tempdir");
    let db_path = dir.path().join("sdk-app-kv-rusqlite.db");

    let config = SdkConfig::new("https://api.example.com")
        // Hermetic file-cache location: without a storage path the FileManager disk cache falls back to the
        // shared $TMPDIR/mp_file_cache index, which concurrent test processes race on (sporadic
        // "disk I/O error" during PRAGMA/CREATE). Recorded in proto-notes.md.
        .with_storage_path(dir.path().join("sdk-storage").to_string_lossy().to_string())
        .with_allow_placeholder_rpc_transport(true)
        .with_storage_backend(StorageBackend::Rusqlite {
            path: db_path.to_string_lossy().to_string(),
        })
        .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);

    let mut client = SdkClient::new(config).await.expect("create sdk client");
    client.initialize().await.expect("initialize sdk client");

    client
        .kv_set("kv-rusqlite", b"hello-rusqlite")
        .await
        .expect("kv_set should succeed");
    assert_eq!(
        client
            .kv_get("kv-rusqlite")
            .await
            .expect("kv_get should succeed"),
        Some(b"hello-rusqlite".to_vec())
    );

    client
        .kv_set_ttl("kv-rusqlite", 0)
        .await
        .expect("kv_set_ttl should succeed");
    assert_eq!(
        client
            .kv_get("kv-rusqlite")
            .await
            .expect("kv_get after ttl should succeed"),
        None
    );

    let _ = client.shutdown().await;
}

#[tokio::test]
async fn test_app_kv_redb_backend_app_id_isolation() {
    let dir = tempdir().expect("create tempdir");
    let db_path = dir.path().join("sdk-app-kv-redb.redb");
    let redb_path = db_path.to_string_lossy().to_string();

    let config_a = SdkConfig::new("https://api.example.com")
        .with_app_id(1001)
        .with_allow_placeholder_rpc_transport(true)
        .with_storage_backend(StorageBackend::Redb {
            path: redb_path.clone(),
        })
        .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
    let mut client_a = SdkClient::new(config_a).await.expect("create client_a");
    client_a.initialize().await.expect("initialize client_a");
    client_a
        .kv_set("same-key", b"value-a")
        .await
        .expect("client_a kv_set");
    let _ = client_a.shutdown().await;

    let config_b = SdkConfig::new("https://api.example.com")
        .with_app_id(2002)
        .with_allow_placeholder_rpc_transport(true)
        .with_storage_backend(StorageBackend::Redb {
            path: redb_path.clone(),
        })
        .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
    let mut client_b = SdkClient::new(config_b).await.expect("create client_b");
    client_b.initialize().await.expect("initialize client_b");
    client_b
        .kv_set("same-key", b"value-b")
        .await
        .expect("client_b kv_set");
    let _ = client_b.shutdown().await;

    let config_a_verify = SdkConfig::new("https://api.example.com")
        .with_app_id(1001)
        .with_allow_placeholder_rpc_transport(true)
        .with_storage_backend(StorageBackend::Redb {
            path: redb_path.clone(),
        })
        .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
    let mut client_a_verify = SdkClient::new(config_a_verify)
        .await
        .expect("create client_a_verify");
    client_a_verify
        .initialize()
        .await
        .expect("initialize client_a_verify");
    assert_eq!(
        client_a_verify
            .kv_get("same-key")
            .await
            .expect("client_a_verify kv_get"),
        Some(b"value-a".to_vec())
    );
    let _ = client_a_verify.shutdown().await;

    let config_b_verify = SdkConfig::new("https://api.example.com")
        .with_app_id(2002)
        .with_allow_placeholder_rpc_transport(true)
        .with_storage_backend(StorageBackend::Redb { path: redb_path })
        .with_updates_storage_backend(updates::UpdatesStorageBackend::Memory);
    let mut client_b_verify = SdkClient::new(config_b_verify)
        .await
        .expect("create client_b_verify");
    client_b_verify
        .initialize()
        .await
        .expect("initialize client_b_verify");
    assert_eq!(
        client_b_verify
            .kv_get("same-key")
            .await
            .expect("client_b_verify kv_get"),
        Some(b"value-b".to_vec())
    );
    let _ = client_b_verify.shutdown().await;
}
