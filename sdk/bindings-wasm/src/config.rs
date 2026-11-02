//! Configuration for WASM bindings

use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

const DEFAULT_FILE_TRANSFER_MAX_CONNECTIONS_PER_DEVICE: u32 = 4;
const DEFAULT_FILE_TRANSFER_IDLE_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_FILE_TRANSFER_REQUEST_TIMEOUT_MS: u64 = 300_000;

/// SDK Configuration for WASM
#[wasm_bindgen]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkConfig {
    #[serde(default)]
    app_id: i64,
    api_endpoint: String,
    storage_path: Option<String>,
    cache_size_limit: u64,
    chunk_size: u32,
    enable_auto_retry: bool,
    file_transport_mode: String,
    file_transfer_max_connections_per_device: u32,
    file_transfer_idle_timeout_ms: u64,
    file_transfer_request_timeout_ms: u64,
    device_name: Option<String>,
}

#[wasm_bindgen]
impl SdkConfig {
    /// Create a new SDK configuration
    #[wasm_bindgen(constructor)]
    pub fn new(api_endpoint: String) -> Self {
        Self {
            app_id: 0,
            api_endpoint,
            storage_path: None,
            cache_size_limit: 100 * 1024 * 1024, // 100MB
            chunk_size: 1024 * 1024,             // 1MB
            enable_auto_retry: true,
            file_transport_mode: "auto".to_string(),
            file_transfer_max_connections_per_device:
                DEFAULT_FILE_TRANSFER_MAX_CONNECTIONS_PER_DEVICE,
            file_transfer_idle_timeout_ms: DEFAULT_FILE_TRANSFER_IDLE_TIMEOUT_MS,
            file_transfer_request_timeout_ms: DEFAULT_FILE_TRANSFER_REQUEST_TIMEOUT_MS,
            device_name: None,
        }
    }

    /// Get the tenant app_id for local isolation domain
    #[wasm_bindgen(getter)]
    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    /// Set the tenant app_id for local isolation domain
    #[wasm_bindgen(setter)]
    pub fn set_app_id(&mut self, app_id: i64) {
        self.app_id = app_id;
    }

    /// Get the API endpoint
    #[wasm_bindgen(getter)]
    pub fn api_endpoint(&self) -> String {
        self.api_endpoint.clone()
    }

    /// Set the API endpoint
    #[wasm_bindgen(setter)]
    pub fn set_api_endpoint(&mut self, endpoint: String) {
        self.api_endpoint = endpoint;
    }

    /// Get the storage path: on wasm this is the IndexedDB database name prefix `P` (the
    /// browser equivalent of the native storage directory): stores are `P`, `P_updates`, ...
    #[wasm_bindgen(getter)]
    pub fn storage_path(&self) -> Option<String> {
        self.storage_path.clone()
    }

    /// Set the storage path (IndexedDB database name prefix on wasm, see the getter).
    #[wasm_bindgen(setter)]
    pub fn set_storage_path(&mut self, path: Option<String>) {
        self.storage_path = path;
    }

    /// Get the cache size limit
    #[wasm_bindgen(getter)]
    pub fn cache_size_limit(&self) -> u64 {
        self.cache_size_limit
    }

    /// Set the cache size limit
    #[wasm_bindgen(setter)]
    pub fn set_cache_size_limit(&mut self, limit: u64) {
        self.cache_size_limit = limit;
    }

    /// Get the chunk size
    #[wasm_bindgen(getter)]
    pub fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    /// Set the chunk size
    #[wasm_bindgen(setter)]
    pub fn set_chunk_size(&mut self, size: u32) {
        self.chunk_size = size;
    }

    /// Get auto retry setting
    #[wasm_bindgen(getter)]
    pub fn enable_auto_retry(&self) -> bool {
        self.enable_auto_retry
    }

    /// Set auto retry setting
    #[wasm_bindgen(setter)]
    pub fn set_enable_auto_retry(&mut self, enable: bool) {
        self.enable_auto_retry = enable;
    }

    /// Get file transport mode ("auto" | "http" | "rpc")
    #[wasm_bindgen(getter)]
    pub fn file_transport_mode(&self) -> String {
        self.file_transport_mode.clone()
    }

    /// Set file transport mode ("auto" | "http" | "rpc")
    #[wasm_bindgen(setter)]
    pub fn set_file_transport_mode(&mut self, mode: String) {
        let normalized = mode.trim().to_ascii_lowercase();
        self.file_transport_mode = match normalized.as_str() {
            "http" => "http".to_string(),
            "rpc" => "rpc".to_string(),
            _ => "auto".to_string(),
        };
    }

    /// Get max dedicated file-transfer connections per device.
    #[wasm_bindgen(getter)]
    pub fn file_transfer_max_connections_per_device(&self) -> u32 {
        self.file_transfer_max_connections_per_device
    }

    /// Set max dedicated file-transfer connections per device.
    #[wasm_bindgen(setter)]
    pub fn set_file_transfer_max_connections_per_device(&mut self, value: u32) {
        self.file_transfer_max_connections_per_device = value.max(1);
    }

    /// Get idle timeout for dedicated file-transfer connections in milliseconds.
    #[wasm_bindgen(getter)]
    pub fn file_transfer_idle_timeout_ms(&self) -> u64 {
        self.file_transfer_idle_timeout_ms
    }

    /// Set idle timeout for dedicated file-transfer connections in milliseconds.
    #[wasm_bindgen(setter)]
    pub fn set_file_transfer_idle_timeout_ms(&mut self, value: u64) {
        self.file_transfer_idle_timeout_ms = value.max(1);
    }

    /// Get per-request timeout for file-transfer RPC in milliseconds.
    #[wasm_bindgen(getter)]
    pub fn file_transfer_request_timeout_ms(&self) -> u64 {
        self.file_transfer_request_timeout_ms
    }

    /// Set per-request timeout for file-transfer RPC in milliseconds.
    #[wasm_bindgen(setter)]
    pub fn set_file_transfer_request_timeout_ms(&mut self, value: u64) {
        self.file_transfer_request_timeout_ms = value.max(1);
    }

    /// Get the protocol device name reported through initConnection.
    #[wasm_bindgen(getter)]
    pub fn device_name(&self) -> Option<String> {
        self.device_name.clone()
    }

    /// Set the protocol device name reported through initConnection.
    #[wasm_bindgen(setter)]
    pub fn set_device_name(&mut self, name: Option<String>) {
        self.device_name = name
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
    }
}

impl SdkConfig {
    pub(crate) fn apply_device_metadata(&self, config: &mut mp_sdk_core::SdkConfig) {
        if let Some(device_name) = self.device_name() {
            config.device.device_model = device_name;
            config.device.platform = "web".to_string();
        }
    }

    pub(crate) fn apply_file_transfer_config(&self, config: &mut mp_sdk_core::SdkConfig) {
        config.file_transfer_connections = mp_sdk_core::FileTransferConnectionConfig {
            max_connections_per_device: self.file_transfer_max_connections_per_device.max(1)
                as usize,
            idle_timeout_ms: self.file_transfer_idle_timeout_ms.max(1),
            request_timeout_ms: self.file_transfer_request_timeout_ms.max(1),
        };
    }
}
