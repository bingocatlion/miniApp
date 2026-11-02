//! Owl SDK WASM Bindings
//!
//! This crate provides WebAssembly bindings for the Owl SDK using wasm-bindgen.
//! It enables the core Rust SDK to be used from JavaScript and TypeScript in
//! web browsers and Node.js environments.

use js_sys::Promise;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

// Import the `console.log` function from the `console` module
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console)]
    fn log(s: &str);
}

// Define a macro to make console logging easier
macro_rules! console_log {
    ($($t:tt)*) => (log(&format_args!($($t)*).to_string()))
}

/// Maps the wasm `storage_path` onto IndexedDB stores. Browsers have no directories, so the
/// storage-directory rule (D-SDK-FFI-01, `mp_sdk_core::storage_layout`) becomes a database
/// name prefix `P`: messaging/app kv in `P`, updates in `P_updates` (file tasks `P_file_tasks`).
fn configure_app_kv_storage(core_cfg: &mut mp_sdk_core::SdkConfig, kv_db_name: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        core_cfg.storage_backend = Some(mp_sdk_core::StorageBackend::IndexedDb {
            database_name: kv_db_name.to_string(),
        });
        core_cfg.updates_storage_backend =
            Some(mp_sdk_core::updates::UpdatesStorageBackend::IndexedDb {
                database_name: mp_sdk_core::storage_layout::wasm_store_name(kv_db_name, "updates"),
            });
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = kv_db_name;
        core_cfg.storage_backend = Some(mp_sdk_core::StorageBackend::Memory);
        core_cfg.updates_storage_backend =
            Some(mp_sdk_core::updates::UpdatesStorageBackend::Memory);
    }
}

fn configure_core_storage_from_wasm_config(wasm_cfg: &SdkConfig) -> mp_sdk_core::SdkConfig {
    let mut core_cfg = mp_sdk_core::SdkConfig::new(wasm_cfg.api_endpoint());
    core_cfg.app_id = wasm_cfg.app_id();
    core_cfg.storage_path = wasm_cfg.storage_path();
    wasm_cfg.apply_device_metadata(&mut core_cfg);
    wasm_cfg.apply_file_transfer_config(&mut core_cfg);
    let db_name = core_cfg
        .storage_path
        .clone()
        .unwrap_or_else(|| "mp_sdk_wasm_app_kv".to_string());
    configure_app_kv_storage(&mut core_cfg, &db_name);
    core_cfg
}

// The wasm `SdkClient` below wraps the upstream IM all-in-one client, so this crate needs `im`
// until the `host` / `console-*` builds replace it (fork-plan §3, f6 group 7).
#[cfg(not(feature = "im"))]
compile_error!(
    "mp-sdk-wasm currently requires feature `im`: its SdkClient wraps the IM client until the \
     host / console-* builds land (f6 group 7)"
);

#[cfg(feature = "animation")]
mod animation;
mod auth;
mod callbacks;
mod compat;
mod config;
mod error;
mod file;
#[cfg(feature = "im")]
mod messaging;
#[cfg(feature = "p2p")]
mod p2p;
mod storage;
mod utils;

#[cfg(feature = "animation")]
pub use animation::*;
pub use auth::*;
pub use callbacks::*;
pub use compat::*;
pub use config::*;
pub use error::*;
pub use file::*;
#[cfg(feature = "im")]
pub use messaging::*;
#[cfg(feature = "p2p")]
pub use p2p::*;
pub use storage::*;
pub use utils::*;

/// Main SDK Client for WASM
#[wasm_bindgen]
pub struct SdkClient {
    config: SdkConfig,
    auth_manager: Option<AuthManager>,
    file_manager: Option<FileManager>,
    messaging_client: Option<MessagingClient>,
    storage_manager: Option<StorageManager>,
    initialized: bool,
}

#[wasm_bindgen]
impl SdkClient {
    /// Create a new SDK client
    #[wasm_bindgen(constructor)]
    pub fn new(config: SdkConfig) -> Self {
        Self {
            config,
            auth_manager: None,
            file_manager: None,
            messaging_client: None,
            storage_manager: None,
            initialized: false,
        }
    }

    /// Initialize the SDK client
    #[wasm_bindgen]
    pub fn initialize(&mut self) -> Promise {
        if self.storage_manager.is_none() {
            self.storage_manager = Some(StorageManager::new("mp_sdk".to_string()));
        }
        let mut storage = self
            .storage_manager
            .as_ref()
            .map(StorageManager::duplicate)
            .unwrap_or_else(|| StorageManager::new("mp_sdk".to_string()));
        self.initialized = true;

        wasm_bindgen_futures::future_to_promise(async move {
            // Initialize storage first
            let storage_init = storage.initialize();
            JsFuture::from(storage_init).await?;

            console_log!("Owl SDK initialized with IndexedDB storage");
            Ok(JsValue::from("SDK initialized successfully"))
        })
    }

    /// Get the authentication manager
    #[wasm_bindgen]
    pub fn get_auth_manager(&mut self) -> AuthManager {
        if self.auth_manager.is_none() {
            self.auth_manager = Some(AuthManager::new(self.config.api_endpoint()));
        }
        self.auth_manager
            .as_ref()
            .map(AuthManager::duplicate)
            .unwrap_or_else(|| AuthManager::new(self.config.api_endpoint()))
    }

    /// Get the file manager
    #[wasm_bindgen]
    pub fn get_file_manager(&mut self) -> FileManager {
        if self.auth_manager.is_none() {
            self.auth_manager = Some(AuthManager::new(self.config.api_endpoint()));
        }
        let auth = self
            .auth_manager
            .as_ref()
            .map(AuthManager::duplicate)
            .unwrap_or_else(|| AuthManager::new(self.config.api_endpoint()));

        if self.file_manager.is_none() {
            let file_client = FileClient::new(self.config.api_endpoint(), &auth);
            self.file_manager = Some(FileManager::new(&file_client));
        }
        self.file_manager
            .as_ref()
            .map(FileManager::duplicate)
            .unwrap_or_else(|| {
                let auth = self.get_auth_manager();
                let file_client = FileClient::new(self.config.api_endpoint(), &auth);
                FileManager::new(&file_client)
            })
    }

    /// Get the messaging client
    #[wasm_bindgen]
    pub fn get_messaging_client(&mut self) -> MessagingClient {
        if self.auth_manager.is_none() {
            self.auth_manager = Some(AuthManager::new(self.config.api_endpoint()));
        }
        let auth = self
            .auth_manager
            .as_ref()
            .map(AuthManager::duplicate)
            .unwrap_or_else(|| AuthManager::new(self.config.api_endpoint()));

        if self.messaging_client.is_none() {
            self.messaging_client = Some(MessagingClient::new(self.config.api_endpoint(), &auth));
        }
        self.messaging_client
            .as_ref()
            .map(MessagingClient::duplicate)
            .unwrap_or_else(|| {
                let auth = self.get_auth_manager();
                MessagingClient::new(self.config.api_endpoint(), &auth)
            })
    }

    /// Get the storage manager
    #[wasm_bindgen]
    pub fn get_storage_manager(&mut self) -> StorageManager {
        if self.storage_manager.is_none() {
            self.storage_manager = Some(StorageManager::new("mp_sdk".to_string()));
        }
        self.storage_manager
            .as_ref()
            .map(StorageManager::duplicate)
            .unwrap_or_else(|| StorageManager::new("mp_sdk".to_string()))
    }

    /// Check if the SDK is ready
    #[wasm_bindgen]
    pub fn is_ready(&self) -> bool {
        self.initialized
    }

    /// Shutdown the SDK
    #[wasm_bindgen]
    pub fn shutdown(&mut self) -> Promise {
        self.initialized = false;
        self.messaging_client = None;
        self.file_manager = None;
        self.auth_manager = None;
        self.storage_manager = None;

        wasm_bindgen_futures::future_to_promise(async move {
            // Perform cleanup operations
            Ok(JsValue::from("SDK shutdown complete"))
        })
    }

    /// Report local feed compatibility usage stats to admin backend.
    #[wasm_bindgen]
    pub fn report_feed_compat_usage_to_admin(
        &mut self,
        admin_base_url: String,
        mode: Option<String>,
        auth_token: Option<String>,
        reset_local_after_report: bool,
    ) -> Promise {
        let auth = self.get_auth_manager();
        let messaging = MessagingClient::new(self.config.api_endpoint(), &auth);
        messaging.report_feed_compat_usage_to_admin(
            admin_base_url,
            mode,
            auth_token,
            reset_local_after_report,
        )
    }

    /// Shutdown SDK after attempting feed compatibility usage report.
    ///
    /// This method always attempts local shutdown state cleanup even when report fails.
    #[wasm_bindgen]
    pub fn shutdown_with_feed_compat_report(
        &mut self,
        admin_base_url: String,
        mode: Option<String>,
        auth_token: Option<String>,
        reset_local_after_report: bool,
    ) -> Promise {
        let report_promise = self.report_feed_compat_usage_to_admin(
            admin_base_url,
            mode,
            auth_token,
            reset_local_after_report,
        );
        self.initialized = false;
        self.messaging_client = None;
        self.file_manager = None;
        self.auth_manager = None;
        self.storage_manager = None;

        wasm_bindgen_futures::future_to_promise(async move {
            JsFuture::from(report_promise).await?;
            Ok(JsValue::from("SDK shutdown complete"))
        })
    }

    /// Get SDK configuration
    #[wasm_bindgen]
    pub fn get_config(&self) -> SdkConfig {
        self.config.clone()
    }

    /// Store app KV value.
    #[wasm_bindgen(js_name = kvSet)]
    pub fn kv_set(&mut self, key: String, value: Vec<u8>) -> Promise {
        let mut core_cfg = configure_core_storage_from_wasm_config(&self.config);
        core_cfg.allow_placeholder_rpc_transport = true;

        wasm_bindgen_futures::future_to_promise(async move {
            let mut core_client = mp_sdk_core::SdkClient::new(core_cfg)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .initialize()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .kv_set(&key, &value)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .shutdown()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Retrieve app KV value.
    #[wasm_bindgen(js_name = kvGet)]
    pub fn kv_get(&mut self, key: String) -> Promise {
        let mut core_cfg = configure_core_storage_from_wasm_config(&self.config);
        core_cfg.allow_placeholder_rpc_transport = true;

        wasm_bindgen_futures::future_to_promise(async move {
            let mut core_client = mp_sdk_core::SdkClient::new(core_cfg)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .initialize()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            let out = core_client
                .kv_get(&key)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .shutdown()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            match out {
                Some(bytes) => Ok(js_sys::Uint8Array::from(bytes.as_slice()).into()),
                None => Ok(JsValue::NULL),
            }
        })
    }

    /// Set app KV TTL.
    #[wasm_bindgen(js_name = kvSetTtl)]
    pub fn kv_set_ttl(&mut self, key: String, ttl_secs: u64) -> Promise {
        let mut core_cfg = configure_core_storage_from_wasm_config(&self.config);
        core_cfg.allow_placeholder_rpc_transport = true;

        wasm_bindgen_futures::future_to_promise(async move {
            let mut core_client = mp_sdk_core::SdkClient::new(core_cfg)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .initialize()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .kv_set_ttl(&key, ttl_secs)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .shutdown()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Store app KV value with TTL.
    #[wasm_bindgen(js_name = kvSetWithTtl)]
    pub fn kv_set_with_ttl(&mut self, key: String, value: Vec<u8>, ttl_secs: u64) -> Promise {
        let mut core_cfg = configure_core_storage_from_wasm_config(&self.config);
        core_cfg.allow_placeholder_rpc_transport = true;

        wasm_bindgen_futures::future_to_promise(async move {
            let mut core_client = mp_sdk_core::SdkClient::new(core_cfg)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .initialize()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .kv_set_with_ttl(&key, &value, ttl_secs)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .shutdown()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Delete app KV value.
    #[wasm_bindgen(js_name = kvDelete)]
    pub fn kv_delete(&mut self, key: String) -> Promise {
        let mut core_cfg = configure_core_storage_from_wasm_config(&self.config);
        core_cfg.allow_placeholder_rpc_transport = true;

        wasm_bindgen_futures::future_to_promise(async move {
            let mut core_client = mp_sdk_core::SdkClient::new(core_cfg)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .initialize()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .kv_delete(&key)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .shutdown()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Pull P2P mailbox envelopes, persist locally, then ack-delete server rows.
    ///
    /// Only built with the off-by-default `p2p` feature.
    #[cfg(feature = "p2p")]
    #[wasm_bindgen(js_name = syncP2pMailboxOnce)]
    pub fn sync_p2p_mailbox_once(
        &mut self,
        account_id: i64,
        device_id: i64,
        limit: i32,
        now_ms: u64,
    ) -> Promise {
        let core_cfg = configure_core_storage_from_wasm_config(&self.config);

        wasm_bindgen_futures::future_to_promise(async move {
            let mut core_client = mp_sdk_core::SdkClient::new(core_cfg)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .initialize()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            let summary = core_client
                .sdk_api()
                .map_err(|e| JsValue::from_str(&e.to_string()))?
                .sync_p2p_mailbox_once(account_id, device_id, limit, now_ms)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            core_client
                .shutdown()
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            let json = serde_json::json!({
                "pulled_count": summary.pulled_count,
                "acked_count": summary.acked_count,
                "deleted_item_ids": summary.deleted_item_ids,
                "missing_item_ids": summary.missing_item_ids,
            });
            Ok(JsValue::from_str(&json.to_string()))
        })
    }
}

/// Initialize the WASM module
#[wasm_bindgen(start)]
pub fn init() {
    // Set up panic hook for better error messages
    console_error_panic_hook::set_once();

    // Initialize tracing for WASM
    tracing_wasm::set_as_global_default();

    console_log!("Owl SDK WASM initialized");
}

/// Get the SDK version
#[wasm_bindgen]
pub fn sdk_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Get build information
#[wasm_bindgen]
pub fn build_info() -> JsValue {
    let info = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "git_sha": option_env!("VERGEN_GIT_SHA").unwrap_or("unknown"),
        "build_timestamp": option_env!("BUILD_TIMESTAMP").unwrap_or("unknown"),
        "target": "wasm32-unknown-unknown",
    });

    serde_wasm_bindgen::to_value(&info).unwrap_or(JsValue::NULL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn test_sdk_version() {
        let version = sdk_version();
        assert!(!version.is_empty());
    }

    #[wasm_bindgen_test]
    fn test_build_info() {
        let info = build_info();
        assert!(!info.is_null());
    }

    #[test]
    fn test_wasm_config_applies_file_transfer_connection_config_to_core() {
        let mut config = SdkConfig::new("https://api.example.com".to_string());
        config.set_file_transfer_max_connections_per_device(6);
        config.set_file_transfer_idle_timeout_ms(12_000);
        config.set_file_transfer_request_timeout_ms(34_000);

        let core_config = configure_core_storage_from_wasm_config(&config);

        assert_eq!(
            core_config
                .file_transfer_connections
                .max_connections_per_device,
            6
        );
        assert_eq!(
            core_config.file_transfer_connections.idle_timeout_ms,
            12_000
        );
        assert_eq!(
            core_config.file_transfer_connections.request_timeout_ms,
            34_000
        );
    }
}
