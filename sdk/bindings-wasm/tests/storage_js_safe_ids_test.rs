//! Browser regression tests for the IndexedDB i64 precision bug (SDK-FIX 1).
//!
//! The IndexedDB backend round-trips every record through a JS number. Before
//! the fix, `expires_at: i64::MAX` and record ids near `i64::MIN` came back as
//! `9223372036854776000`, so every persisted payload failed to deserialize
//! ("invalid value: integer `9223372036854776000`, expected i64").
//! Each test opens a *fresh* `WasmStorageManager` for reads, so the in-memory
//! cache cannot hide the persisted representation.
#![cfg(target_arch = "wasm32")]

use mp_sdk_core::messaging_client::ClientDeviceInfo;
use mp_sdk_core::storage_manager::{
    DeviceRecord, ImProtocolClientStorage, StorageConfig, StorageManager, WasmStorageManager,
};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Builds a config bound to a unique IndexedDB database for one test.
fn config_for(prefix: &str) -> StorageConfig {
    let now = js_sys::Date::now() as u64;
    let rand = (js_sys::Math::random() * 1_000_000.0) as u64;
    StorageConfig {
        app_id: 7,
        database_name: Some(format!("{prefix}_{now}_{rand}")),
        ..StorageConfig::default()
    }
}

#[wasm_bindgen_test(async)]
async fn session_data_survives_a_fresh_manager() {
    let config = config_for("sdkfix_session_data");
    let writer = WasmStorageManager::new(config.clone())
        .await
        .expect("writer");
    writer
        .store_session_data("app:7:kv:k1", &[1, 2, 3, 4])
        .await
        .expect("store");

    let reader = WasmStorageManager::new(config).await.expect("reader");
    let loaded = reader
        .load_session_data("app:7:kv:k1")
        .await
        .expect("load must not fail on precision loss");
    assert_eq!(loaded, Some(vec![1, 2, 3, 4]));
}

#[wasm_bindgen_test(async)]
async fn deleted_session_data_stays_deleted_for_a_fresh_manager() {
    let config = config_for("sdkfix_session_delete");
    let writer = WasmStorageManager::new(config.clone())
        .await
        .expect("writer");
    writer
        .store_session_data("gone", &[5])
        .await
        .expect("store");
    writer.delete_session_data("gone").await.expect("delete");

    let reader = WasmStorageManager::new(config).await.expect("reader");
    assert_eq!(reader.load_session_data("gone").await.expect("load"), None);
}

#[wasm_bindgen_test(async)]
async fn device_info_survives_a_fresh_manager() {
    let config = config_for("sdkfix_device_info");
    let device = ClientDeviceInfo {
        device_id: 42,
        user_id: 9_007_199_254_740_991,
        device_name: "browser".to_string(),
        platform: "web".to_string(),
        is_active: true,
        last_seen: 1_761_000_000,
    };
    let writer = WasmStorageManager::new(config.clone())
        .await
        .expect("writer");
    writer.store_device_info(&device).await.expect("store");

    let reader = WasmStorageManager::new(config).await.expect("reader");
    let loaded = reader
        .load_device_info()
        .await
        .expect("load must not fail on precision loss")
        .expect("device info present");
    assert_eq!(loaded.device_id, 42);
    assert_eq!(loaded.user_id, 9_007_199_254_740_991);
    assert_eq!(loaded.device_name, "browser");
}

#[wasm_bindgen_test(async)]
async fn unreadable_legacy_record_is_absent_not_an_error() {
    // A record shaped exactly like the pre-fix writer produced it: id near
    // i64::MIN (legacy device-info id) and expires_at = i64::MAX.
    let config = config_for("sdkfix_legacy");
    let manager = WasmStorageManager::new(config.clone())
        .await
        .expect("manager");
    manager
        .im_storage()
        .store_device_record(DeviceRecord {
            device_id: i64::MIN + 7,
            symmetric_key: vec![0; 32],
            device_info: Some("{}".to_string()),
            created_at: 1,
            expires_at: i64::MAX,
        })
        .await
        .expect("write legacy-shaped record");

    let reader = WasmStorageManager::new(config).await.expect("reader");
    assert!(
        reader
            .load_device_info()
            .await
            .expect("legacy must not error")
            .is_none(),
        "unreadable legacy record is reported as absent"
    );
}
