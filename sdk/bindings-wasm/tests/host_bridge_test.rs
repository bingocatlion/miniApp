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
export function interceptDeviceRegistration() {
    const original = window.fetch;
    window.fetch = (request, options) => {
        if (request.url === 'http://127.0.0.1/v1/dist/device:register') {
            if (request.method !== 'POST' || !request.headers.has('x-host-sign')) {
                throw new Error('device registration was not signed');
            }
            return Promise.resolve(new Response(JSON.stringify({
                code: 1206,
                error_key: 'error.user.device_limit',
                message: 'Too many devices',
                request_id: 'fixture-browser-request',
                details: { limit: 3 },
            }), { status: 403, headers: { 'content-type': 'application/json' } }));
        }
        return original.call(window, request, options);
    };
    return () => { window.fetch = original; };
}
"#)]
extern "C" {
    fn config() -> JsValue;
    fn ports() -> JsValue;
    #[wasm_bindgen(js_name = interceptDeviceRegistration)]
    fn intercept_device_registration() -> js_sys::Function;
}

struct FetchRestore(js_sys::Function);

impl Drop for FetchRestore {
    /// Restores the browser's fetch function even if a contract assertion fails.
    fn drop(&mut self) {
        let _ = self.0.call0(&JsValue::UNDEFINED);
    }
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

/// Device registration failures keep the issuer's structured record across the browser host.
#[wasm_bindgen_test]
async fn should_keep_the_platform_failure_record_in_a_browser_host() {
    let _restore = FetchRestore(intercept_device_registration());
    let config = config();
    js_sys::Reflect::set(
        &config,
        &"storageRoot".into(),
        &"host-wasm-rejection-contract".into(),
    )
    .unwrap();
    let sdk = MpSdk::create(config, ports()).await.unwrap();
    let result = sdk
        .prepare_launch("mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ".into())
        .await;
    sdk.shutdown().await;
    let error = result.unwrap_err();
    assert_eq!(field(&error, "code").as_f64(), Some(1206.0));
    assert_eq!(
        field(&error, "error_key").as_string().as_deref(),
        Some("error.user.device_limit")
    );
    assert_eq!(
        field(&error, "message").as_string().as_deref(),
        Some("Too many devices")
    );
    assert_eq!(
        field(&error, "request_id").as_string().as_deref(),
        Some("fixture-browser-request")
    );
    assert_eq!(
        field(&field(&error, "details"), "limit").as_f64(),
        Some(3.0)
    );
    assert_eq!(field(&error, "retryable").as_bool(), Some(false));
    assert_eq!(
        field(&error, "retry_class").as_string().as_deref(),
        Some("R0")
    );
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
