//! Platform Adapter for Native and WASM
//!
//! This module provides platform-specific implementations that abstract the differences
//! between native and WASM environments while providing a unified interface.
//!
//! Layering (f6 task 2.6): this file keeps platform detection and transport / storage
//! selection, which every build needs. The IM pieces — the `PlatformAdapter` /
//! `PlatformMessagingClient` / `PlatformStorage` / `PlatformTransport` traits and their native
//! and wasm implementations, DC discovery and the im-protocol update-to-message mapping — live
//! in `platform_adapter_im.rs` behind feature `im` and are re-exported from here unchanged.
//!
//! Requirements:
//! - 2.1: Native platforms use TCP transport with full im-protocol features and Redb storage
//! - 2.2: WASM platforms use WebSocket transport with browser-compatible subset and IndexedDB storage
//! - 7.1: Native platforms use TCP transport with im-protocol's native networking
//! - 7.2: Web platforms use WebSocket transport with im-protocol's web compatibility layer
//! - 7.3: Platform switching maintains message continuity and encryption key consistency
//! - 7.4: Transport failures gracefully fallback and retry using im-protocol's resilience mechanisms

use serde::{Deserialize, Serialize};

/// IM platform adapters, messaging clients, storages and transports.
#[cfg(feature = "im")]
#[path = "platform_adapter_im.rs"]
mod im;
#[cfg(feature = "im")]
pub use im::*;

/// Platform-specific configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformConfig {
    /// Server URL for connections
    pub server_url: String,

    /// Connection timeout in milliseconds
    pub connection_timeout_ms: u64,

    /// Maximum retry attempts
    pub max_retry_attempts: u32,

    /// Retry delay in milliseconds
    pub retry_delay_ms: u64,

    /// Platform-specific storage path (native only)
    pub storage_path: Option<String>,

    /// Platform-specific database name (WASM only)
    pub database_name: Option<String>,

    /// Enable debug logging
    pub debug_logging: bool,
}

impl Default for PlatformConfig {
    fn default() -> Self {
        Self {
            server_url: "ws://localhost:8081".to_string(),
            connection_timeout_ms: 30000,
            max_retry_attempts: 3,
            retry_delay_ms: 5000,
            storage_path: None,
            database_name: Some("mp_messaging".to_string()),
            debug_logging: false,
        }
    }
}

/// Platform type enumeration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlatformType {
    /// Native platform (supports TCP, full features, Redb storage)
    Native,
    /// WASM platform (WebSocket only, browser subset, IndexedDB storage)
    Wasm,
}

/// Platform capabilities
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    /// Platform type
    pub platform_type: PlatformType,

    /// Supports TCP connections
    pub supports_tcp: bool,

    /// Supports WebSocket connections
    pub supports_websocket: bool,

    /// Supports server functionality
    pub supports_server: bool,

    /// Default storage backend
    pub default_storage: String,

    /// Supported transport protocols
    pub supported_transports: Vec<String>,

    /// Maximum concurrent connections
    pub max_connections: Option<u32>,

    /// Supports file system access
    pub supports_filesystem: bool,
}

/// Transport type for platform-specific connections
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportType {
    /// TCP transport (native only)
    Tcp,
    /// WebSocket transport (both platforms)
    WebSocket,
}

/// Storage type for platform-specific persistence
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageType {
    /// Redb embedded database (native only)
    Redb,
    /// IndexedDB browser storage (WASM only)
    IndexedDb,
    /// In-memory storage (fallback)
    InMemory,
}

/// Utility function to get current platform type
pub fn get_current_platform() -> PlatformType {
    #[cfg(target_arch = "wasm32")]
    return PlatformType::Wasm;

    #[cfg(not(target_arch = "wasm32"))]
    return PlatformType::Native;
}

/// Utility function to check if a transport is supported on current platform
pub fn is_transport_supported(transport: TransportType) -> bool {
    match get_current_platform() {
        PlatformType::Native => true, // Native supports both TCP and WebSocket
        PlatformType::Wasm => matches!(transport, TransportType::WebSocket), // WASM only supports WebSocket
    }
}

/// Utility function to check if a storage type is supported on current platform
pub fn is_storage_supported(storage: StorageType) -> bool {
    match get_current_platform() {
        PlatformType::Native => matches!(storage, StorageType::Redb | StorageType::InMemory),
        PlatformType::Wasm => matches!(storage, StorageType::IndexedDb | StorageType::InMemory),
    }
}

#[cfg(test)]
mod platform_tests {
    use super::*;

    #[test]
    fn should_report_host_platform() {
        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(get_current_platform(), PlatformType::Native);
        #[cfg(target_arch = "wasm32")]
        assert_eq!(get_current_platform(), PlatformType::Wasm);
    }

    #[test]
    fn should_match_transport_and_storage_support_to_platform() {
        assert!(is_transport_supported(TransportType::WebSocket));
        assert!(is_storage_supported(StorageType::InMemory));
        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(is_transport_supported(TransportType::Tcp));
            assert!(is_storage_supported(StorageType::Redb));
            assert!(!is_storage_supported(StorageType::IndexedDb));
        }
        #[cfg(target_arch = "wasm32")]
        {
            assert!(!is_transport_supported(TransportType::Tcp));
            assert!(is_storage_supported(StorageType::IndexedDb));
        }
    }

    #[test]
    fn should_default_platform_config_to_local_ws() {
        let config = PlatformConfig::default();
        assert_eq!(config.server_url, "ws://localhost:8081");
        assert_eq!(config.database_name.as_deref(), Some("mp_messaging"));
        assert!(config.storage_path.is_none());
    }
}
