//! Device proof shared by the manifest token issuer and SDKs.

/// Create the bytes signed by the enrolled Ed25519 device key.
pub fn signing_input(device_key_ref: &str, timestamp: i64) -> String {
    format!("mp-mt-rotate\n{device_key_ref}\n{timestamp}")
}
