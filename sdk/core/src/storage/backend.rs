//! Storage backend enumeration for unified storage configuration

use serde::{Deserialize, Serialize};

/// Storage backend types supporting both Native and WASM platforms
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StorageBackend {
    /// Native: SQLite-based storage (rusqlite)
    #[cfg(not(target_arch = "wasm32"))]
    Rusqlite { path: String },

    /// Native: Redb embedded key-value storage
    #[cfg(not(target_arch = "wasm32"))]
    Redb { path: String },

    /// WASM: Browser IndexedDB storage
    #[cfg(target_arch = "wasm32")]
    IndexedDb { database_name: String },

    /// WASM: SQLite compiled to WASM (sqlite-wasm-rs)
    #[cfg(target_arch = "wasm32")]
    SqliteWasm { database_name: String },

    /// In-memory storage (cross-platform, for testing)
    Memory,
}
