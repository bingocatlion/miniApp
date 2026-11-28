//! Calls the browser's device signing port without transferring the private key.

use js_sys::{Function, Promise, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

pub(crate) enum SignatureError {
    Rejected,
    Malformed,
}

/// Accepts an immediate or asynchronous Ed25519 signature from the Web host.
pub(crate) async fn sign_device(
    callback: &Function,
    input: &[u8],
) -> Result<[u8; 64], SignatureError> {
    let returned = callback
        .call1(&JsValue::UNDEFINED, &Uint8Array::from(input))
        .map_err(|_| SignatureError::Rejected)?;
    let value = JsFuture::from(Promise::resolve(&returned))
        .await
        .map_err(|_| SignatureError::Rejected)?;
    let bytes = value
        .dyn_into::<Uint8Array>()
        .map_err(|_| SignatureError::Malformed)?;
    if bytes.length() != 64 {
        return Err(SignatureError::Malformed);
    }
    let mut signature = [0; 64];
    bytes.copy_to(&mut signature);
    Ok(signature)
}
