//! Browser contracts for the platform host facade.

#![cfg(all(feature = "host", target_arch = "wasm32"))]

use mp_sdk_wasm::MpSdk;
use wasm_bindgen::{prelude::*, JsValue};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen(inline_js = r#"
export function config() {
    return {
        hostKey: 'hk_' + 'A'.repeat(24),
        hostSecret: 'A'.repeat(43),
        baseUrl: 'http://127.0.0.1',
        storageRoot: 'host-wasm-contract',
        deviceId: 'host-contract-device',
    };
}
export function ports() {
    return {
        devicePublicKey: new Uint8Array(32).fill(2),
        signDevice() { throw new Error('unexpected signature'); },
    };
}
"#)]
extern "C" {
    fn config() -> JsValue;
    fn ports() -> JsValue;
}

/// Reads a plain object field from a serialized SDK response.
fn field(value: &JsValue, name: &str) -> JsValue {
    js_sys::Reflect::get(value, &name.into()).unwrap()
}

/// Host configuration failure must reject with a structured error.
#[wasm_bindgen_test]
async fn should_reject_invalid_browser_host_configuration() {
    let error = MpSdk::create(JsValue::NULL, JsValue::NULL)
        .await
        .err()
        .unwrap();
    assert_eq!(field(&error, "code").as_f64(), Some(1001.0));
    let error = MpSdk::create(config(), JsValue::NULL).await.err().unwrap();
    assert_eq!(field(&error, "code").as_f64(), Some(1001.0));
}

/// A host may be created without network or signing and closed idempotently.
#[wasm_bindgen_test]
async fn should_release_the_browser_host_on_shutdown() {
    let sdk = MpSdk::create(config(), ports()).await.unwrap();
    let initial = sdk.readiness().unwrap();
    assert_eq!(field(&initial, "foundation").as_string().unwrap(), "ready");
    assert_eq!(field(&initial, "im").as_string().unwrap(), "disabled");
    sdk.shutdown().await;
    sdk.shutdown().await;
    assert_eq!(
        field(&sdk.readiness().unwrap_err(), "code").as_f64(),
        Some(9010.0)
    );
    let stopped = sdk.readiness().unwrap_err();
    assert_eq!(
        field(&stopped, "error_key").as_string().as_deref(),
        Some("sdk.not_initialized")
    );
    assert_eq!(
        field(&stopped, "retry_class").as_string().as_deref(),
        Some("R0")
    );
    assert_eq!(field(&stopped, "retryable").as_bool(), Some(false));
}

/// Uses the optional legacy mailbox on the browser event loop that created it.
#[cfg(feature = "p2p")]
#[wasm_bindgen_test]
fn should_keep_the_p2p_mailbox_available_on_its_browser_thread() {
    use mp_sdk_core::p2p::{MemoryP2pStorage, P2pMailboxStore};
    use std::sync::Arc;

    let storage: Arc<dyn P2pMailboxStore> = Arc::new(MemoryP2pStorage::new(81));
    let api = mp_sdk_core::SdkApi::new().with_p2p_mailbox_storage(storage.clone());
    assert!(Arc::ptr_eq(api.p2p_mailbox_storage().unwrap(), &storage));
}
