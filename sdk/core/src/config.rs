//! SDK Configuration
//!
//! This module defines the configuration structure for the Owl SDK.

use crate::storage::StorageBackend;
#[cfg(feature = "im")]
use crate::updates::UpdatesStorageBackend;
use serde::{Deserialize, Serialize};

/// Default invoke layer propagated by SDK runtime to im-protocol ApiRequest.
pub const DEFAULT_SDK_INVOKE_LAYER: i32 = 201;

pub const DEFAULT_FILE_TRANSFER_MAX_CONNECTIONS_PER_DEVICE: usize = 4;
pub const DEFAULT_FILE_TRANSFER_IDLE_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_FILE_TRANSFER_REQUEST_TIMEOUT_MS: u64 = 300_000;

fn default_invoke_layer() -> i32 {
    DEFAULT_SDK_INVOKE_LAYER
}

/// File transport strategy for SDK file upload/download path selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FileTransportMode {
    /// Prefer protocol runtime when available, fallback to HTTP otherwise.
    #[default]
    Auto,
    /// Force HTTP endpoints (`/api/v1/files/*`) even when protocol runtime exists.
    Http,
    /// Force protocol runtime (`file.*` RPC); return error when runtime is absent.
    Rpc,
}

/// Configuration for the SDK file-transfer-only protocol connection pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTransferConnectionConfig {
    pub max_connections_per_device: usize,
    pub idle_timeout_ms: u64,
    pub request_timeout_ms: u64,
}

impl Default for FileTransferConnectionConfig {
    fn default() -> Self {
        Self {
            max_connections_per_device: DEFAULT_FILE_TRANSFER_MAX_CONNECTIONS_PER_DEVICE,
            idle_timeout_ms: DEFAULT_FILE_TRANSFER_IDLE_TIMEOUT_MS,
            request_timeout_ms: DEFAULT_FILE_TRANSFER_REQUEST_TIMEOUT_MS,
        }
    }
}

/// Configuration for the Owl SDK
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkConfig {
    /// SDK 实例所属 app_id（0 表示兼容单租户/历史模式）
    #[serde(default)]
    pub app_id: i64,

    /// 默认 invokeWithLayer 语义层号（由 SDK 升级时按业务调整）。
    #[serde(default = "default_invoke_layer")]
    pub invoke_layer: i32,

    /// Optional device metadata reported through protocol initConnection.
    #[serde(default)]
    pub device: SdkDeviceMetadata,

    /// API endpoint URL
    pub api_endpoint: String,

    /// Optional storage **directory** for local data (decision 2026-10-28, D-SDK-FFI-01).
    ///
    /// For `Some(D)` the SDK keeps `D/messaging_storage.db`, `D/updates_storage.db`, the
    /// file-task sidecar and `D/file_cache/` inside `D` and creates `D` when it is missing; see
    /// [`crate::storage_layout`]. `":memory:"` keeps every database in memory. A database file
    /// path (an existing file, or a name ending in `.db`/`.sqlite`/...) is rejected with
    /// "storage_path must be a directory". On wasm the value is a database name prefix. `None`
    /// keeps the CWD-relative defaults (`./messaging_storage.db`).
    pub storage_path: Option<String>,

    /// Cache size limit in bytes
    pub cache_size_limit: u64,

    /// Chunk size for file operations in bytes
    pub chunk_size: u32,

    /// Enable automatic retry for failed operations
    pub enable_auto_retry: bool,

    /// Logging configuration
    pub logging: LoggingConfig,

    /// Network timeout configuration
    pub timeouts: TimeoutConfig,

    /// Updates 同步系统配置（可选）
    #[serde(default)]
    #[cfg(feature = "im")]
    pub updates: Option<crate::updates::UpdatesConfig>,

    /// 存储后端配置（可选，默认使用storage_path）
    #[serde(default)]
    pub storage_backend: Option<StorageBackend>,

    /// Updates存储后端配置（可选）
    #[serde(default)]
    #[cfg(feature = "im")]
    pub updates_storage_backend: Option<UpdatesStorageBackend>,

    /// P2P聊天服务器配置（可选，默认关闭）。
    #[serde(default)]
    #[cfg(feature = "p2p")]
    pub p2p: Option<crate::p2p::P2pConfig>,

    /// File upload/download transport mode.
    #[serde(default)]
    pub file_transport_mode: FileTransportMode,

    /// File-transfer-only connection pool configuration.
    #[serde(default)]
    pub file_transfer_connections: FileTransferConnectionConfig,

    /// Whether to allow initialization with placeholder local RPC transport.
    ///
    /// When `false`, `SdkClient::initialize()` requires callers to inject a real
    /// protocol transport via `initialize_with_protocol_runtime(...)` or
    /// `initialize_with_rpc_transport(...)`.
    #[serde(default)]
    pub allow_placeholder_rpc_transport: bool,

    /// Compatibility gate for legacy SecretChat protocol path.
    ///
    /// Default is `false`. When disabled, SDK should prioritize the new
    /// `e2ee.* + uk-sdk-crypto` path and keep legacy encrypted-chat path as
    /// compatibility-only.
    #[serde(default)]
    pub legacy_secret_chat_enabled: bool,
}

/// Device metadata reported by SDK protocol sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkDeviceMetadata {
    /// Human-readable device model/name.
    pub device_model: String,

    /// Platform label such as native, wasm, iOS or Android.
    pub platform: String,

    /// Operating system or runtime version.
    pub system_version: String,

    /// Application version.
    pub app_version: String,

    /// System language code.
    pub system_lang_code: String,

    /// Language pack identifier.
    pub lang_pack: String,

    /// UI language code.
    pub lang_code: String,
}

impl Default for SdkDeviceMetadata {
    fn default() -> Self {
        let system_lang_code = std::env::var("LANG")
            .ok()
            .and_then(|value| value.split('.').next().map(str::to_string))
            .map(|value| value.replace('_', "-"))
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "en-US".to_string());
        let lang_code = system_lang_code
            .split('-')
            .next()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("en")
            .to_string();
        Self {
            device_model: if cfg!(target_arch = "wasm32") {
                "Mp Web SDK".to_string()
            } else {
                format!("Owl SDK {}", std::env::consts::ARCH)
            },
            platform: if cfg!(target_arch = "wasm32") {
                "wasm".to_string()
            } else {
                "native".to_string()
            },
            system_version: if cfg!(target_arch = "wasm32") {
                "wasm32".to_string()
            } else {
                std::env::consts::OS.to_string()
            },
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            system_lang_code,
            lang_pack: "default".to_string(),
            lang_code,
        }
    }
}

/// Logging configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    /// Log level (trace, debug, info, warn, error)
    pub level: String,

    /// Enable file logging
    pub enable_file_logging: bool,

    /// Log file path (if file logging is enabled)
    pub log_file_path: Option<String>,

    /// Enable structured JSON logging
    pub enable_json_format: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_string(),
            enable_file_logging: false,
            log_file_path: None,
            enable_json_format: false,
        }
    }
}

/// Timeout configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeoutConfig {
    /// Connection timeout in seconds
    pub connect_timeout_secs: u64,

    /// Request timeout in seconds
    pub request_timeout_secs: u64,

    /// File operation timeout in seconds
    pub file_operation_timeout_secs: u64,
}

impl Default for TimeoutConfig {
    fn default() -> Self {
        Self {
            connect_timeout_secs: 30,
            request_timeout_secs: 60,
            file_operation_timeout_secs: 300, // 5 minutes
        }
    }
}

impl Default for SdkConfig {
    fn default() -> Self {
        Self {
            app_id: 0,
            invoke_layer: DEFAULT_SDK_INVOKE_LAYER,
            device: SdkDeviceMetadata::default(),
            api_endpoint: "https://api.owl.example.com".to_string(),
            storage_path: None,
            cache_size_limit: 100 * 1024 * 1024, // 100MB
            chunk_size: 1024 * 1024,             // 1MB
            enable_auto_retry: true,
            logging: LoggingConfig::default(),
            timeouts: TimeoutConfig::default(),
            #[cfg(feature = "im")]
            updates: None,
            storage_backend: None,
            #[cfg(feature = "im")]
            updates_storage_backend: None,
            #[cfg(feature = "p2p")]
            p2p: None,
            file_transport_mode: FileTransportMode::Auto,
            file_transfer_connections: FileTransferConnectionConfig::default(),
            allow_placeholder_rpc_transport: false,
            legacy_secret_chat_enabled: false,
        }
    }
}

impl SdkConfig {
    /// Create a new configuration with the given API endpoint
    pub fn new(api_endpoint: impl Into<String>) -> Self {
        Self {
            api_endpoint: api_endpoint.into(),
            ..Default::default()
        }
    }

    /// Set sdk app_id isolation scope
    pub fn with_app_id(mut self, app_id: i64) -> Self {
        self.app_id = app_id;
        self
    }

    /// Set sdk invoke layer propagated to im-protocol ApiRequest.
    pub fn with_invoke_layer(mut self, invoke_layer: i32) -> Self {
        self.invoke_layer = invoke_layer;
        self
    }

    /// Set device metadata reported through protocol initConnection.
    pub fn with_device_metadata(mut self, device: SdkDeviceMetadata) -> Self {
        self.device = device;
        self
    }

    /// Set the storage directory (see [`SdkConfig::storage_path`]); not a database file path.
    pub fn with_storage_path(mut self, path: impl Into<String>) -> Self {
        self.storage_path = Some(path.into());
        self
    }

    /// Set the cache size limit
    pub fn with_cache_size_limit(mut self, limit: u64) -> Self {
        self.cache_size_limit = limit;
        self
    }

    /// Set the chunk size for file operations
    pub fn with_chunk_size(mut self, size: u32) -> Self {
        self.chunk_size = size;
        self
    }

    /// Enable or disable automatic retry
    pub fn with_auto_retry(mut self, enable: bool) -> Self {
        self.enable_auto_retry = enable;
        self
    }

    /// Set the logging configuration
    pub fn with_logging(mut self, logging: LoggingConfig) -> Self {
        self.logging = logging;
        self
    }

    /// Set the timeout configuration
    pub fn with_timeouts(mut self, timeouts: TimeoutConfig) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Set the storage backend
    pub fn with_storage_backend(mut self, backend: StorageBackend) -> Self {
        self.storage_backend = Some(backend);
        self
    }

    #[cfg(feature = "im")]
    /// Set the updates storage backend
    pub fn with_updates_storage_backend(mut self, backend: UpdatesStorageBackend) -> Self {
        self.updates_storage_backend = Some(backend);
        self
    }

    /// Set file transport mode.
    pub fn with_file_transport_mode(mut self, mode: FileTransportMode) -> Self {
        self.file_transport_mode = mode;
        self
    }

    /// Set file-transfer-only connection pool configuration.
    pub fn with_file_transfer_connection_config(
        mut self,
        config: FileTransferConnectionConfig,
    ) -> Self {
        self.file_transfer_connections = config;
        self
    }

    /// Allow or disallow placeholder local RPC transport during initialization.
    pub fn with_allow_placeholder_rpc_transport(mut self, allow: bool) -> Self {
        self.allow_placeholder_rpc_transport = allow;
        self
    }

    /// Enables or disables legacy SecretChat compatibility path.
    pub fn with_legacy_secret_chat_enabled(mut self, enabled: bool) -> Self {
        self.legacy_secret_chat_enabled = enabled;
        self
    }

    /// Validate the configuration
    pub fn validate(&self) -> crate::SdkResult<()> {
        use crate::error::SdkError;

        if self.api_endpoint.is_empty() {
            return Err(SdkError::InvalidInput(
                "API endpoint cannot be empty".to_string(),
            ));
        }
        if self.invoke_layer <= 0 {
            return Err(SdkError::InvalidInput(
                "invoke_layer must be positive".to_string(),
            ));
        }
        if self.device.device_model.trim().is_empty() {
            return Err(SdkError::InvalidInput(
                "device.device_model cannot be empty".to_string(),
            ));
        }
        if self.device.system_version.trim().is_empty() {
            return Err(SdkError::InvalidInput(
                "device.system_version cannot be empty".to_string(),
            ));
        }
        if self.device.app_version.trim().is_empty() {
            return Err(SdkError::InvalidInput(
                "device.app_version cannot be empty".to_string(),
            ));
        }

        // Validate URL format
        if let Err(e) = crate::utils::validate_url(&self.api_endpoint) {
            return Err(SdkError::InvalidInput(format!(
                "Invalid API endpoint URL: {}",
                e
            )));
        }

        if self.chunk_size == 0 {
            return Err(SdkError::InvalidInput(
                "Chunk size must be greater than 0".to_string(),
            ));
        }

        if self.cache_size_limit == 0 {
            return Err(SdkError::InvalidInput(
                "Cache size limit must be greater than 0".to_string(),
            ));
        }

        if self.app_id < 0 {
            return Err(SdkError::InvalidInput(
                "app_id must be greater than or equal to 0".to_string(),
            ));
        }

        // Validate chunk size is reasonable (between 1KB and 100MB)
        if self.chunk_size < 1024 || self.chunk_size > 100 * 1024 * 1024 {
            return Err(SdkError::InvalidInput(
                "Chunk size must be between 1KB and 100MB".to_string(),
            ));
        }

        // Validate logging level
        let valid_levels = ["trace", "debug", "info", "warn", "error"];
        if !valid_levels.contains(&self.logging.level.as_str()) {
            return Err(SdkError::InvalidInput(format!(
                "Invalid log level '{}'. Must be one of: {}",
                self.logging.level,
                valid_levels.join(", ")
            )));
        }

        // Validate timeout values
        if self.timeouts.connect_timeout_secs == 0 {
            return Err(SdkError::InvalidInput(
                "Connect timeout must be greater than 0".to_string(),
            ));
        }

        if self.timeouts.request_timeout_secs == 0 {
            return Err(SdkError::InvalidInput(
                "Request timeout must be greater than 0".to_string(),
            ));
        }

        if self.timeouts.file_operation_timeout_secs == 0 {
            return Err(SdkError::InvalidInput(
                "File operation timeout must be greater than 0".to_string(),
            ));
        }
        if self.file_transfer_connections.max_connections_per_device == 0 {
            return Err(SdkError::InvalidInput(
                "file_transfer_connections.max_connections_per_device must be greater than 0"
                    .to_string(),
            ));
        }
        if self.file_transfer_connections.idle_timeout_ms == 0 {
            return Err(SdkError::InvalidInput(
                "file_transfer_connections.idle_timeout_ms must be greater than 0".to_string(),
            ));
        }
        if self.file_transfer_connections.request_timeout_ms == 0 {
            return Err(SdkError::InvalidInput(
                "file_transfer_connections.request_timeout_ms must be greater than 0".to_string(),
            ));
        }

        // Validate storage path if provided
        if let Some(storage_path) = &self.storage_path {
            if storage_path.is_empty() {
                return Err(SdkError::InvalidInput(
                    "Storage path cannot be empty".to_string(),
                ));
            }
            // `storage_path` is a directory (D-SDK-FFI-01); database file names are rejected.
            crate::storage_layout::StorageLayout::parse(Some(storage_path))?;
        }

        Ok(())
    }
}

// Implement the Configuration trait
impl crate::traits::Configuration for SdkConfig {
    fn validate(&self) -> crate::SdkResult<()> {
        self.validate()
    }

    fn api_endpoint(&self) -> &str {
        &self.api_endpoint
    }

    fn storage_path(&self) -> Option<&str> {
        self.storage_path.as_deref()
    }

    fn cache_size_limit(&self) -> u64 {
        self.cache_size_limit
    }

    fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    fn enable_auto_retry(&self) -> bool {
        self.enable_auto_retry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = SdkConfig::default();
        assert_eq!(config.app_id, 0);
        assert_eq!(config.invoke_layer, DEFAULT_SDK_INVOKE_LAYER);
        assert!(!config.device.device_model.is_empty());
        assert!(!config.device.app_version.is_empty());
        assert_eq!(config.api_endpoint, "https://api.owl.example.com");
        assert!(config.storage_path.is_none());
        assert_eq!(config.cache_size_limit, 100 * 1024 * 1024);
        assert_eq!(config.chunk_size, 1024 * 1024);
        assert!(config.enable_auto_retry);
        assert_eq!(config.logging.level, "info");
        assert!(!config.logging.enable_file_logging);
        assert_eq!(config.timeouts.connect_timeout_secs, 30);
        assert_eq!(config.file_transport_mode, FileTransportMode::Auto);
        assert_eq!(
            config.file_transfer_connections,
            FileTransferConnectionConfig::default()
        );
        assert!(!config.allow_placeholder_rpc_transport);
    }

    #[test]
    fn test_config_builder() {
        let logging_config = LoggingConfig {
            level: "debug".to_string(),
            enable_file_logging: true,
            log_file_path: Some("/tmp/sdk.log".to_string()),
            enable_json_format: true,
        };

        let timeout_config = TimeoutConfig {
            connect_timeout_secs: 10,
            request_timeout_secs: 30,
            file_operation_timeout_secs: 120,
        };

        let config = SdkConfig::new("https://api.example.com")
            .with_app_id(1001)
            .with_invoke_layer(305)
            .with_storage_path("/tmp/storage")
            .with_cache_size_limit(50 * 1024 * 1024)
            .with_chunk_size(512 * 1024)
            .with_auto_retry(false)
            .with_file_transport_mode(FileTransportMode::Rpc)
            .with_allow_placeholder_rpc_transport(true)
            .with_logging(logging_config.clone())
            .with_timeouts(timeout_config.clone());

        assert_eq!(config.app_id, 1001);
        assert_eq!(config.invoke_layer, 305);
        assert_eq!(config.api_endpoint, "https://api.example.com");
        assert_eq!(config.storage_path, Some("/tmp/storage".to_string()));
        assert_eq!(config.cache_size_limit, 50 * 1024 * 1024);
        assert_eq!(config.chunk_size, 512 * 1024);
        assert!(!config.enable_auto_retry);
        assert_eq!(config.file_transport_mode, FileTransportMode::Rpc);
        assert!(config.allow_placeholder_rpc_transport);
        assert_eq!(config.logging.level, "debug");
        assert!(config.logging.enable_file_logging);
        assert_eq!(config.timeouts.connect_timeout_secs, 10);
    }

    #[test]
    fn test_config_validation() {
        let valid_config = SdkConfig::default();
        assert!(valid_config.validate().is_ok());

        // Test invalid API endpoint
        let invalid_config = SdkConfig {
            api_endpoint: "".to_string(),
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        // Test invalid chunk size
        let invalid_config = SdkConfig {
            chunk_size: 0,
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        // Test invalid log level
        let invalid_config = SdkConfig {
            logging: LoggingConfig {
                level: "invalid".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        // Test invalid timeout
        let invalid_config = SdkConfig {
            timeouts: TimeoutConfig {
                connect_timeout_secs: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        let invalid_config = SdkConfig {
            app_id: -1,
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        let invalid_config = SdkConfig {
            invoke_layer: 0,
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        let invalid_config = SdkConfig {
            device: SdkDeviceMetadata {
                device_model: String::new(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        let invalid_config = SdkConfig {
            device: SdkDeviceMetadata {
                system_version: String::new(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());

        let invalid_config = SdkConfig {
            device: SdkDeviceMetadata {
                app_version: String::new(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(invalid_config.validate().is_err());
    }

    #[test]
    fn test_storage_backend_config() {
        let config =
            SdkConfig::new("https://api.example.com").with_storage_backend(StorageBackend::Memory);

        assert!(config.storage_backend.is_some());
        match config.storage_backend.unwrap() {
            StorageBackend::Memory => {}
            _ => panic!("Expected Memory backend"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_rusqlite_backend_config() {
        let config = SdkConfig::new("https://api.example.com").with_storage_backend(
            StorageBackend::Rusqlite {
                path: "/tmp/test.db".to_string(),
            },
        );

        assert!(config.storage_backend.is_some());
    }
}
