#![cfg(target_arch = "wasm32")]

use js_sys::Uint8Array;
use mp_sdk_wasm::{SdkClient, SdkConfig};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

fn unique_db_name(prefix: &str) -> String {
    let now = js_sys::Date::now() as u64;
    format!("{prefix}_{now}")
}

#[wasm_bindgen_test(async)]
async fn test_wasm_app_kv_roundtrip_and_delete() {
    let mut config = SdkConfig::new("https://api.example.com".to_string());
    config.set_storage_path(Some(unique_db_name("wasm_app_kv_roundtrip")));
    config.set_app_id(1001);

    let mut client = SdkClient::new(config);

    JsFuture::from(client.kv_set("k1".to_string(), vec![1, 2, 3, 4]))
        .await
        .expect("kv_set should succeed");

    let value = JsFuture::from(client.kv_get("k1".to_string()))
        .await
        .expect("kv_get should succeed");
    assert!(!value.is_null(), "kv_get should return non-null value");
    assert_eq!(Uint8Array::new(&value).to_vec(), vec![1, 2, 3, 4]);

    JsFuture::from(client.kv_delete("k1".to_string()))
        .await
        .expect("kv_delete should succeed");
    let deleted = JsFuture::from(client.kv_get("k1".to_string()))
        .await
        .expect("kv_get after delete should succeed");
    assert!(deleted.is_null(), "deleted key should return null");
}

#[wasm_bindgen_test(async)]
async fn test_wasm_app_kv_ttl() {
    let mut config = SdkConfig::new("https://api.example.com".to_string());
    config.set_storage_path(Some(unique_db_name("wasm_app_kv_ttl")));
    config.set_app_id(1002);

    let mut client = SdkClient::new(config);
    JsFuture::from(client.kv_set("ttl-key".to_string(), vec![9, 9, 9]))
        .await
        .expect("kv_set should succeed");
    JsFuture::from(client.kv_set_ttl("ttl-key".to_string(), 0))
        .await
        .expect("kv_set_ttl should succeed");
    let expired = JsFuture::from(client.kv_get("ttl-key".to_string()))
        .await
        .expect("kv_get after ttl should succeed");
    assert!(expired.is_null(), "ttl expired key should return null");
}

#[wasm_bindgen_test(async)]
async fn test_wasm_app_kv_app_id_isolation() {
    let shared_db = unique_db_name("wasm_app_kv_scope");

    let mut cfg_a = SdkConfig::new("https://api.example.com".to_string());
    cfg_a.set_storage_path(Some(shared_db.clone()));
    cfg_a.set_app_id(2001);
    let mut client_a = SdkClient::new(cfg_a);
    JsFuture::from(client_a.kv_set("shared".to_string(), vec![2, 0, 0, 1]))
        .await
        .expect("client_a kv_set");

    let mut cfg_b = SdkConfig::new("https://api.example.com".to_string());
    cfg_b.set_storage_path(Some(shared_db));
    cfg_b.set_app_id(2002);
    let mut client_b = SdkClient::new(cfg_b);
    JsFuture::from(client_b.kv_set("shared".to_string(), vec![2, 0, 0, 2]))
        .await
        .expect("client_b kv_set");

    let value_a = JsFuture::from(client_a.kv_get("shared".to_string()))
        .await
        .expect("client_a kv_get");
    let value_b = JsFuture::from(client_b.kv_get("shared".to_string()))
        .await
        .expect("client_b kv_get");

    assert_eq!(Uint8Array::new(&value_a).to_vec(), vec![2, 0, 0, 1]);
    assert_eq!(Uint8Array::new(&value_b).to_vec(), vec![2, 0, 0, 2]);
}
