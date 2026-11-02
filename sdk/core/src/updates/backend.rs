//! Updates存储后端枚举

use serde::{Deserialize, Serialize};

/// Updates存储后端类型
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UpdatesStorageBackend {
    #[cfg(not(target_arch = "wasm32"))]
    Rusqlite {
        path: String,
    },

    #[cfg(not(target_arch = "wasm32"))]
    Redb {
        path: String,
    },

    #[cfg(target_arch = "wasm32")]
    IndexedDb {
        database_name: String,
    },

    #[cfg(target_arch = "wasm32")]
    SqliteWasm {
        database_name: String,
    },

    Memory,
}

impl UpdatesStorageBackend {
    /// 创建默认的Native后端
    #[cfg(not(target_arch = "wasm32"))]
    pub fn default_native(path: &str) -> Self {
        Self::Rusqlite {
            path: path.to_string(),
        }
    }

    /// 创建默认的WASM后端
    #[cfg(target_arch = "wasm32")]
    pub fn default_wasm(database_name: &str) -> Self {
        Self::IndexedDb {
            database_name: database_name.to_string(),
        }
    }
}
