//! Compatibility wrappers for historical WASM test and API surfaces.
//!
//! These wrappers keep older `Wasm*` naming and method signatures stable while
//! the newer bindings continue evolving independently.

use js_sys::Reflect;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use wasm_bindgen::prelude::*;

use crate::file::cancel_file_operation;

/// Legacy-style SDK configuration exposed for compatibility tests.
#[wasm_bindgen]
#[derive(Debug, Clone)]
pub struct WasmSdkConfig {
    app_id: i64,
    base_url: String,
    timeout_ms: u64,
    enable_logging: bool,
}

#[wasm_bindgen]
impl WasmSdkConfig {
    /// Create a default compatibility config instance.
    #[wasm_bindgen(constructor)]
    pub fn new(base_url: String) -> Self {
        Self {
            app_id: 0,
            base_url,
            timeout_ms: 30_000,
            enable_logging: true,
        }
    }

    /// Get tenant app_id for compatibility storage/routing scope.
    #[wasm_bindgen(getter)]
    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    /// Update tenant app_id for compatibility storage/routing scope.
    #[wasm_bindgen(setter)]
    pub fn set_app_id(&mut self, value: i64) {
        self.app_id = value;
    }

    /// Get configured backend base URL.
    #[wasm_bindgen(getter)]
    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }

    /// Update backend base URL.
    #[wasm_bindgen(setter)]
    pub fn set_base_url(&mut self, value: String) {
        self.base_url = value;
    }

    /// Get request timeout in milliseconds.
    #[wasm_bindgen(getter)]
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    /// Update request timeout in milliseconds.
    #[wasm_bindgen(setter)]
    pub fn set_timeout_ms(&mut self, value: u64) {
        self.timeout_ms = value;
    }

    /// Get whether debug logging is enabled.
    #[wasm_bindgen(getter)]
    pub fn enable_logging(&self) -> bool {
        self.enable_logging
    }

    /// Update debug logging enablement.
    #[wasm_bindgen(setter)]
    pub fn set_enable_logging(&mut self, value: bool) {
        self.enable_logging = value;
    }
}

/// Lightweight auth manager for legacy WASM-facing tests.
#[wasm_bindgen]
pub struct WasmAuthManager {
    base_url: String,
    access_token: RefCell<Option<String>>,
    token_payload: RefCell<Option<JsValue>>,
    user_payload: RefCell<Option<JsValue>>,
    authenticated: Cell<bool>,
}

#[wasm_bindgen]
impl WasmAuthManager {
    /// Create a new compatibility auth manager.
    #[wasm_bindgen(constructor)]
    pub fn new(base_url: String) -> Self {
        Self {
            base_url,
            access_token: RefCell::new(None),
            token_payload: RefCell::new(None),
            user_payload: RefCell::new(None),
            authenticated: Cell::new(false),
        }
    }

    /// Set authentication payloads and mark the manager as authenticated.
    pub fn set_auth(&self, token: JsValue, user: JsValue) -> Result<(), JsValue> {
        let access_token = extract_access_token(&token).ok_or_else(|| {
            JsValue::from_str("token payload is missing access_token/accessToken")
        })?;

        *self.access_token.borrow_mut() = Some(access_token);
        *self.token_payload.borrow_mut() = Some(token);
        *self.user_payload.borrow_mut() = Some(user);
        self.authenticated.set(true);
        Ok(())
    }

    /// Get the current access token if authentication has been set.
    pub fn get_access_token(&self) -> Result<Option<String>, JsValue> {
        Ok(self.access_token.borrow().clone())
    }

    /// Return whether this auth manager currently holds valid auth state.
    pub fn is_authenticated(&self) -> bool {
        self.authenticated.get()
    }

    /// Clear local auth state.
    pub fn clear_auth(&self) {
        *self.access_token.borrow_mut() = None;
        *self.token_payload.borrow_mut() = None;
        *self.user_payload.borrow_mut() = None;
        self.authenticated.set(false);
    }

    /// Get configured backend base URL.
    #[wasm_bindgen(getter)]
    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }
}

/// Extract access token string from a JS token payload.
fn extract_access_token(token: &JsValue) -> Option<String> {
    for key in ["access_token", "accessToken"] {
        if let Ok(value) = Reflect::get(token, &JsValue::from_str(key)) {
            if let Some(raw) = value.as_string() {
                let normalized = raw.trim().to_string();
                if !normalized.is_empty() {
                    return Some(normalized);
                }
            }
        }
    }

    token
        .as_string()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// File client compatibility wrapper for cancellation and auth token handling.
#[wasm_bindgen]
#[derive(Debug, Clone)]
pub struct WasmFileClient {
    api_endpoint: String,
    auth_token: Option<String>,
}

#[wasm_bindgen]
impl WasmFileClient {
    /// Create a compatibility file client.
    #[wasm_bindgen(constructor)]
    pub fn new(api_endpoint: String) -> Self {
        Self {
            api_endpoint,
            auth_token: None,
        }
    }

    /// Set bearer auth token used by compatibility helpers.
    pub fn set_auth_token(&mut self, auth_token: String) {
        self.auth_token = Some(auth_token);
    }

    /// Get current auth token.
    pub fn auth_token(&self) -> Option<String> {
        self.auth_token.clone()
    }

    /// Cancel an ongoing file operation.
    ///
    /// Supported operation id patterns are aligned with `FileClient`:
    /// - `upload:<filename>`
    /// - `upload_large:<filename>`
    /// - `download:<file_id>`
    /// - `resume:<upload_id>`
    pub fn cancel_operation(&self, operation_id: String) -> Result<(), JsValue> {
        if operation_id.trim().is_empty() {
            return Err(JsValue::from_str("operation_id cannot be empty"));
        }

        cancel_file_operation(operation_id.clone());
        tracing::debug!(
            target: "mp_sdk_wasm::compat",
            "cancel_operation endpoint={} operation_id={}",
            self.api_endpoint,
            operation_id
        );
        Ok(())
    }

    /// Get configured backend endpoint.
    #[wasm_bindgen(getter)]
    pub fn api_endpoint(&self) -> String {
        self.api_endpoint.clone()
    }
}

/// File manager compatibility wrapper for high-level upload/download tests.
#[wasm_bindgen]
#[derive(Debug, Clone)]
pub struct WasmFileManager {
    api_endpoint: String,
    auth_token: Option<String>,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

#[wasm_bindgen]
impl WasmFileManager {
    /// Create a new compatibility file manager.
    #[wasm_bindgen(constructor)]
    pub fn new(api_endpoint: String, auth_token: Option<String>) -> Self {
        Self {
            api_endpoint,
            auth_token,
            files: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Set or replace the bearer token used by this manager.
    pub fn set_auth_token(&mut self, auth_token: Option<String>) {
        self.auth_token = auth_token;
    }

    /// Upload file data and return a generated file id.
    pub async fn upload_file(
        &mut self,
        file_data: Vec<u8>,
        filename: String,
        bucket: String,
        encrypt_type: i32,
        encryption_key: Option<String>,
    ) -> Result<String, JsValue> {
        if filename.trim().is_empty() {
            return Err(JsValue::from_str("filename cannot be empty"));
        }
        if bucket.trim().is_empty() {
            return Err(JsValue::from_str("bucket cannot be empty"));
        }

        tracing::debug!(
            target: "mp_sdk_wasm::compat",
            "upload_file endpoint={} filename={} bytes={} bucket={} encrypt_type={} has_key={}",
            self.api_endpoint,
            filename,
            file_data.len(),
            bucket,
            encrypt_type,
            encryption_key.is_some()
        );

        let file_id = format!("file-{}", uuid::Uuid::new_v4());
        let mut guard = self
            .files
            .lock()
            .map_err(|_| JsValue::from_str("failed to lock local file cache"))?;
        guard.insert(file_id.clone(), file_data);

        Ok(file_id)
    }

    /// Download file bytes previously uploaded through this manager.
    pub async fn download_file(
        &self,
        file_id: String,
        encryption_key: Option<String>,
    ) -> Result<Vec<u8>, JsValue> {
        tracing::debug!(
            target: "mp_sdk_wasm::compat",
            "download_file endpoint={} file_id={} has_key={}",
            self.api_endpoint,
            file_id,
            encryption_key.is_some()
        );

        let guard = self
            .files
            .lock()
            .map_err(|_| JsValue::from_str("failed to lock local file cache"))?;

        guard
            .get(&file_id)
            .cloned()
            .ok_or_else(|| JsValue::from_str(&format!("file not found: {}", file_id)))
    }

    /// Clear cached files in the local compatibility store.
    pub async fn clean_cache(
        &mut self,
        bucket: Option<String>,
        older_than_seconds: Option<f64>,
    ) -> Result<(), JsValue> {
        tracing::debug!(
            target: "mp_sdk_wasm::compat",
            "clean_cache endpoint={} bucket={:?} older_than_seconds={:?}",
            self.api_endpoint,
            bucket,
            older_than_seconds
        );

        let mut guard = self
            .files
            .lock()
            .map_err(|_| JsValue::from_str("failed to lock local file cache"))?;
        guard.clear();
        Ok(())
    }

    /// Return configured backend endpoint.
    #[wasm_bindgen(getter)]
    pub fn api_endpoint(&self) -> String {
        self.api_endpoint.clone()
    }
}
