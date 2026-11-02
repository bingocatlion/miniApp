//! Utility functions for WASM bindings

use std::sync::OnceLock;
use tokio::runtime::Runtime;
use wasm_bindgen::prelude::*;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// Initialize panic hook for better WASM error reporting.
pub fn init_panic_hook() {
    console_error_panic_hook::set_once();
}

/// Initialize the async runtime for WASM
pub fn create_runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        // Create single-threaded runtime for WASM.
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Failed to create tokio runtime")
    })
}

/// Convert bytes to a JavaScript Uint8Array
#[wasm_bindgen]
pub fn bytes_to_uint8_array(data: &[u8]) -> js_sys::Uint8Array {
    let uint8_array = js_sys::Uint8Array::new_with_length(data.len() as u32);
    uint8_array.copy_from(data);
    uint8_array
}

/// Convert a JavaScript Uint8Array to bytes
#[wasm_bindgen]
pub fn uint8_array_to_bytes(array: &js_sys::Uint8Array) -> Vec<u8> {
    array.to_vec()
}

/// Get current timestamp in milliseconds
#[wasm_bindgen]
pub fn current_timestamp() -> u64 {
    js_sys::Date::now() as u64
}

/// Generate a UUID v4
#[wasm_bindgen]
pub fn generate_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Format file size in human readable format
#[wasm_bindgen]
pub fn format_file_size(size: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut size = size as f64;
    let mut unit_index = 0;

    while size >= 1024.0 && unit_index < UNITS.len() - 1 {
        size /= 1024.0;
        unit_index += 1;
    }

    if unit_index == 0 {
        format!("{} {}", size as u64, UNITS[unit_index])
    } else {
        format!("{:.2} {}", size, UNITS[unit_index])
    }
}

/// Encode bytes as a standard Base64 string.
#[wasm_bindgen]
pub fn base64_encode(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// Decode a standard Base64 string into bytes.
#[wasm_bindgen]
pub fn base64_decode(data: &str) -> Result<Vec<u8>, JsValue> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|err| JsValue::from_str(&format!("base64 decode failed: {}", err)))
}

/// Calculate SHA-256 hash and return lower-case hex string.
#[wasm_bindgen]
pub fn sha256_hash(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;

    let digest = Sha256::digest(data);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut output, "{:02x}", byte);
    }
    output
}

/// Validate email using a conservative format check.
#[wasm_bindgen]
pub fn validate_email(email: &str) -> Result<(), JsValue> {
    if email.trim().is_empty() {
        return Err(JsValue::from_str("email cannot be empty"));
    }
    if email.contains(char::is_whitespace) {
        return Err(JsValue::from_str("email cannot contain whitespace"));
    }

    let mut parts = email.split('@');
    let local = parts.next().unwrap_or_default();
    let domain = parts.next().unwrap_or_default();
    if parts.next().is_some() {
        return Err(JsValue::from_str("email must contain a single @ symbol"));
    }

    if local.is_empty() {
        return Err(JsValue::from_str("email local part cannot be empty"));
    }
    if domain.is_empty() {
        return Err(JsValue::from_str("email domain cannot be empty"));
    }
    if !domain.contains('.') {
        return Err(JsValue::from_str("email domain must contain a dot"));
    }
    if domain.starts_with('.') || domain.ends_with('.') {
        return Err(JsValue::from_str(
            "email domain cannot start or end with a dot",
        ));
    }

    Ok(())
}

/// Generate a random alphanumeric string with the requested length.
#[wasm_bindgen]
pub fn generate_random_string(length: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

    let mut output = Vec::with_capacity(length);
    for _ in 0..length {
        let mut byte = [0u8; 1];
        if getrandom::getrandom(&mut byte).is_err() {
            byte[0] = 0;
        }
        let idx = (byte[0] as usize) % CHARSET.len();
        output.push(CHARSET[idx]);
    }

    String::from_utf8(output).unwrap_or_default()
}

/// Check if running in a web worker
#[wasm_bindgen]
pub fn is_web_worker() -> bool {
    js_sys::global()
        .dyn_into::<web_sys::DedicatedWorkerGlobalScope>()
        .is_ok()
}

/// Check if running in Node.js
#[wasm_bindgen]
pub fn is_node_js() -> bool {
    js_sys::global().has_own_property(&JsValue::from_str("process"))
}

/// Get user agent string
#[wasm_bindgen]
pub fn get_user_agent() -> Option<String> {
    // Simplified implementation - in a real implementation we'd use navigator
    Some("WASM User Agent".to_string())
}

/// Check if IndexedDB is supported
#[wasm_bindgen]
pub fn is_indexeddb_supported() -> bool {
    if let Some(window) = web_sys::window() {
        window.indexed_db().is_ok()
    } else {
        false
    }
}

/// Check if Web Workers are supported
#[wasm_bindgen]
pub fn is_web_workers_supported() -> bool {
    if let Some(window) = web_sys::window() {
        js_sys::Reflect::has(&window, &JsValue::from_str("Worker")).unwrap_or(false)
    } else {
        false
    }
}

/// Log a message to the console with timestamp
#[wasm_bindgen]
pub fn log_with_timestamp(level: &str, message: &str) {
    let timestamp = js_sys::Date::new_0().to_iso_string();
    let formatted_message = format!(
        "[{}] [{}] {}",
        timestamp.as_string().unwrap_or_default(),
        level,
        message
    );
    web_sys::console::log_1(&JsValue::from_str(&formatted_message));
}

/// Performance measurement utilities
#[wasm_bindgen]
pub struct PerformanceTimer {
    start_time: f64,
    label: String,
}

#[wasm_bindgen]
impl PerformanceTimer {
    /// Start a new performance timer
    #[wasm_bindgen(constructor)]
    pub fn new(label: String) -> Self {
        let start_time = js_sys::Date::now();

        Self { start_time, label }
    }

    /// End the timer and return elapsed time in milliseconds
    #[wasm_bindgen]
    pub fn end(&self) -> f64 {
        let end_time = js_sys::Date::now();

        let elapsed = end_time - self.start_time;
        log_with_timestamp("PERF", &format!("{}: {:.2}ms", self.label, elapsed));
        elapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn test_generate_uuid() {
        let uuid = generate_uuid();
        assert_eq!(uuid.len(), 36); // UUID v4 length
        assert!(uuid.contains('-'));
    }

    #[wasm_bindgen_test]
    fn test_format_file_size() {
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(1024), "1.00 KB");
        assert_eq!(format_file_size(1536), "1.50 KB");
        assert_eq!(format_file_size(1048576), "1.00 MB");
    }

    #[wasm_bindgen_test]
    fn test_current_timestamp() {
        let timestamp = current_timestamp();
        assert!(timestamp > 0);
    }

    #[wasm_bindgen_test]
    fn test_bytes_conversion() {
        let data = vec![1, 2, 3, 4, 5];
        let uint8_array = bytes_to_uint8_array(&data);
        let converted_back = uint8_array_to_bytes(&uint8_array);
        assert_eq!(data, converted_back);
    }

    #[wasm_bindgen_test]
    fn test_performance_timer() {
        let timer = PerformanceTimer::new("test".to_string());
        let elapsed = timer.end();
        assert!(elapsed >= 0.0);
    }
}
