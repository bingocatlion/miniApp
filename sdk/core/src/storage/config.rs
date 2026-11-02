//! Storage configuration for SDK, im-protocol, and uk-sdk-crypto

use super::backend::StorageBackend;

/// Unified storage configuration for all three storage layers
#[derive(Debug, Clone)]
pub struct SdkStorageConfig {
    /// 当前 SDK 存储域绑定的 app_id
    pub app_id: i64,

    /// SDK's own data storage backend (messages, device info, session data)
    pub sdk_backend: StorageBackend,

    /// im-protocol storage backend (optional, None = not used)
    pub im_protocol_backend: Option<StorageBackend>,

    /// uk-sdk-crypto storage backend (optional, None = not used)
    pub crypto_backend: Option<StorageBackend>,

    /// Enable automatic cleanup of expired data
    pub auto_cleanup: bool,

    /// Cleanup interval in seconds
    pub cleanup_interval_secs: u64,
}

impl Default for SdkStorageConfig {
    fn default() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self {
                app_id: 0,
                sdk_backend: StorageBackend::Rusqlite {
                    path: "./sdk.db".to_string(),
                },
                im_protocol_backend: Some(StorageBackend::Rusqlite {
                    path: "./im_protocol.db".to_string(),
                }),
                crypto_backend: Some(StorageBackend::Rusqlite {
                    path: "./crypto.db".to_string(),
                }),
                auto_cleanup: true,
                cleanup_interval_secs: 3600,
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            Self {
                app_id: 0,
                sdk_backend: StorageBackend::IndexedDb {
                    database_name: "mp_sdk".to_string(),
                },
                im_protocol_backend: Some(StorageBackend::IndexedDb {
                    database_name: "mp_im".to_string(),
                }),
                crypto_backend: Some(StorageBackend::IndexedDb {
                    database_name: "mp_crypto".to_string(),
                }),
                auto_cleanup: true,
                cleanup_interval_secs: 3600,
            }
        }
    }
}
