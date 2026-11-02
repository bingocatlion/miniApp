//! WASM Integration Tests for FileManager
//!
//! **Integration test that needs a live backend** (SDK-FIX 2). It registers and logs in a
//! user and uploads/downloads through a real upstream backend at
//! `http://127.0.0.1:8080` with a `public` bucket. Without that backend, every run fails with
//! `TypeError: Failed to fetch`, so the test is `#[ignore]`d with an explicit reason. It is never
//! silently skipped: the runner reports it as ignored. Run it against a live backend with:
//!
//! ```text
//! CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner CHROMEDRIVER=<chromedriver> \
//!   cargo test -p mp-sdk-wasm --target wasm32-unknown-unknown --test web_integration_test \
//!   -- --include-ignored
//! ```

#![cfg(target_arch = "wasm32")]

use base64::Engine;
use mp_sdk_wasm::WasmFileManager;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

const BASE_URL: &str = "http://127.0.0.1:8080";
const TEST_BUCKET: &str = "public";
const TEST_USERNAME: &str = "testwasm";
const TEST_PASSWORD: &str = "test123456";

#[wasm_bindgen_test]
#[ignore = "integration: requires a live backend at http://127.0.0.1:8080 (run with --include-ignored)"]
async fn test_wasm_file_manager_flow() {
    // 1. Get Token via helper (bypassing SDK Auth for this test to ensure we have a valid token)
    let token_result = login_via_fetch(TEST_USERNAME, TEST_PASSWORD).await;

    let token = match token_result {
        Ok(t) => t,
        Err(_) => {
            console_log!("Login failed, trying register...");
            register_via_fetch(TEST_USERNAME, TEST_PASSWORD)
                .await
                .expect("Register failed");
            login_via_fetch(TEST_USERNAME, TEST_PASSWORD)
                .await
                .expect("Login failed after register")
        }
    };

    // 2. Initialize FileManager with Token
    let mut fm = WasmFileManager::new(BASE_URL.to_string(), Some(token.clone()));

    // 3. Upload Small File (AesGcm)
    let size = 1024 * 50; // 50KB
    let data = vec![0u8; size]; // Zeroes for simplicity
    let filename = "wasm_test.bin".to_string();
    let key = "12345678123456781234567812345678".to_string(); // 32 chars
    let key_b64 = base64::engine::general_purpose::STANDARD.encode(key.as_bytes());

    // Encryption Type 2 = AesGcm
    // Note: upload_file in WasmFileManager takes Vec<u8>
    let fid = fm
        .upload_file(
            data.clone(),
            filename.clone(),
            TEST_BUCKET.to_string(),
            2,
            Some(key_b64.clone()),
        )
        .await
        .map_err(|e| e.as_string().unwrap_or("Unknown error".to_string()))
        .expect("Upload failed");

    console_log!("Uploaded file ID: {}", fid);

    // 4. Download and Decrypt (Browser side)
    let downloaded = fm
        .download_file(fid.clone(), Some(key_b64.clone()))
        .await
        .map_err(|e| e.as_string().unwrap_or("Unknown error".to_string()))
        .expect("Download failed");

    assert_eq!(downloaded.len(), size);
    assert_eq!(downloaded, data);
    console_log!("Download & Decrypt verified");

    // 5. Clean Cache (IndexedDB)
    fm.clean_cache(None, Some(0.0))
        .await
        .expect("Clean cache failed");
}

// Validates that we can reach backend via standard fetch
async fn register_via_fetch(user: &str, pass: &str) -> std::result::Result<(), JsValue> {
    use web_sys::{Request, RequestInit, RequestMode, Response};

    let opts = RequestInit::new();
    opts.set_method("POST");
    opts.set_mode(RequestMode::Cors);

    let body = serde_json::json!({
        "username": user,
        "email": format!("{}@example.com", user),
        "password": pass,
        "password_confirm": pass
    });

    opts.set_body(&JsValue::from_str(&body.to_string()));

    let url = format!("{}/api/v1/auth/register", BASE_URL);
    let request = Request::new_with_str_and_init(&url, &opts)?;
    request.headers().set("Content-Type", "application/json")?;

    let window = web_sys::window().unwrap();
    let resp_value =
        wasm_bindgen_futures::JsFuture::from(window.fetch_with_request(&request)).await?;
    let resp: Response = resp_value.dyn_into()?;

    if resp.status() == 201 || resp.status() == 400 {
        Ok(())
    } else {
        Err(JsValue::from_str(&format!(
            "Register failed: {}",
            resp.status()
        )))
    }
}

async fn login_via_fetch(user: &str, pass: &str) -> std::result::Result<String, JsValue> {
    use web_sys::{Request, RequestInit, RequestMode, Response};

    let opts = RequestInit::new();
    opts.set_method("POST");
    opts.set_mode(RequestMode::Cors);

    let body = serde_json::json!({
        "username": user,
        "password": pass
    });

    opts.set_body(&JsValue::from_str(&body.to_string()));

    let url = format!("{}/api/v1/auth/login", BASE_URL);
    let request = Request::new_with_str_and_init(&url, &opts)?;
    request.headers().set("Content-Type", "application/json")?;

    let window = web_sys::window().unwrap();
    let resp_value =
        wasm_bindgen_futures::JsFuture::from(window.fetch_with_request(&request)).await?;
    let resp: Response = resp_value.dyn_into()?;

    let json = wasm_bindgen_futures::JsFuture::from(resp.json()?).await?;
    let data = js_sys::Reflect::get(&json, &JsValue::from_str("data"))?;
    let token = js_sys::Reflect::get(&data, &JsValue::from_str("accessToken"))?;

    if token.is_string() {
        Ok(token.as_string().unwrap())
    } else {
        Err(JsValue::from_str("No access token"))
    }
}
