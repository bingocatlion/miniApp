//! Placeholder for the private E2EE crypto machine.
//!
//! Upstream bindings-wasm linked `uk_sdk_crypto::wasm_bindings::WasmCryptoMachine`. That crate is
//! denied for migration (UX-60: unaudited crypto, provenance in doubt), so this module keeps the
//! call sites compiling with an API-compatible type whose constructors always fail. Every JS entry
//! point that initialises the private E2EE runtime therefore rejects with a stable
//! `E2EE_RUNTIME_UNAVAILABLE` error and the runtime state is never populated, which disables all
//! downstream encrypt/decrypt/probe paths. Replace this module with an audited crypto backend before
//! enabling private E2EE on the web (see upstream docs/verification/migration/sdk-notes.md).

use js_sys::Uint8Array;
use wasm_bindgen::JsValue;

/// Error code carried by every operation of the placeholder machine.
pub(crate) const E2EE_RUNTIME_UNAVAILABLE: &str = "E2EE_RUNTIME_UNAVAILABLE";

/// Build the JS error returned by every placeholder operation (input: operation name; output: JS error string).
fn unavailable(op: &str) -> JsValue {
    tracing::debug!(
        op,
        code = E2EE_RUNTIME_UNAVAILABLE,
        "private e2ee runtime requested but no crypto backend is linked"
    );
    JsValue::from_str(&format!(
        "{E2EE_RUNTIME_UNAVAILABLE}: private e2ee runtime is not available in this build ({op}); crypto backend not migrated (UX-60)"
    ))
}

/// Status of the local E2EE identity (shape-compatible with the upstream type; never constructed).
#[derive(Debug, Clone, Copy)]
pub(crate) struct WasmE2eeStatus {
    /// Whether E2EE is enabled.
    pub enabled: bool,
}

/// Result of enabling E2EE (never constructed by the placeholder).
#[derive(Debug, Clone, Copy)]
pub(crate) struct WasmE2eeEnableResult;

/// Result of a decrypt call (never constructed by the placeholder).
#[derive(Debug, Clone)]
pub(crate) struct WasmE2eeDecryptResult {
    plaintext: Vec<u8>,
}

impl WasmE2eeDecryptResult {
    /// Decrypted payload as a JS byte array.
    pub(crate) fn plaintext(&self) -> Uint8Array {
        Uint8Array::from(self.plaintext.as_slice())
    }
}

/// API-compatible placeholder for the denied `uk_sdk_crypto` WASM crypto machine.
#[derive(Debug)]
pub(crate) struct WasmCryptoMachine {
    _private: (),
}

impl WasmCryptoMachine {
    /// Always fails: no crypto backend is linked.
    pub(crate) async fn create(
        _user_id: i64,
        _device_id: String,
    ) -> Result<WasmCryptoMachine, JsValue> {
        Err(unavailable("create"))
    }

    /// Always fails: no crypto backend is linked.
    pub(crate) async fn create_with_indexeddb_store(
        _user_id: i64,
        _device_id: String,
        _db_name: String,
        _storage_key: &[u8],
    ) -> Result<WasmCryptoMachine, JsValue> {
        Err(unavailable("create_with_indexeddb_store"))
    }

    /// Always fails: no crypto backend is linked.
    pub(crate) async fn e2ee_check_status(&self) -> Result<WasmE2eeStatus, JsValue> {
        Err(unavailable("e2ee_check_status"))
    }

    /// Always fails: no crypto backend is linked.
    pub(crate) async fn e2ee_enable(
        &self,
        _force_replace: bool,
    ) -> Result<WasmE2eeEnableResult, JsValue> {
        Err(unavailable("e2ee_enable"))
    }

    /// Always fails: no crypto backend is linked.
    pub(crate) async fn e2ee_encrypt(
        &self,
        _peer_user_id: i64,
        _peer_device_id: String,
        _plaintext: &[u8],
        _peer_bundle_json: Option<String>,
    ) -> Result<Uint8Array, JsValue> {
        Err(unavailable("e2ee_encrypt"))
    }

    /// Always fails: no crypto backend is linked.
    pub(crate) async fn e2ee_decrypt(
        &self,
        _peer_user_id: i64,
        _encrypted_bytes: &[u8],
    ) -> Result<WasmE2eeDecryptResult, JsValue> {
        Err(unavailable("e2ee_decrypt"))
    }
}
