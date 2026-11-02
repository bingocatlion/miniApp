//! Unified storage module for SDK, im-protocol, and uk-sdk-crypto
//!
//! This module provides a decoupled, configurable storage architecture that supports:
//! - Native platforms: rusqlite, redb
//! - WASM platforms: IndexedDB, sqlite-wasm-rs
//! - Runtime configuration instead of compile-time feature flags

pub mod backend;
pub mod config;
pub mod factory;
pub mod traits;

// Storage implementations
pub mod memory_impl;
pub mod unified_manager;

#[cfg(not(target_arch = "wasm32"))]
pub mod rusqlite_impl;

#[cfg(not(target_arch = "wasm32"))]
pub mod redb_impl;

#[cfg(target_arch = "wasm32")]
pub mod indexeddb_impl;

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
pub mod sqlite_wasm_impl;

// Re-exports
pub use backend::StorageBackend;
pub use config::SdkStorageConfig;
pub use factory::StorageFactory;
pub use memory_impl::MemorySdkStorage;
pub use traits::{SdkStorage, SdkStorageStats};
pub use unified_manager::UnifiedStorageManager;

#[cfg(not(target_arch = "wasm32"))]
pub use rusqlite_impl::RusqliteSdkStorage;

#[cfg(not(target_arch = "wasm32"))]
pub use redb_impl::RedbSdkStorage;

#[cfg(target_arch = "wasm32")]
pub use indexeddb_impl::IndexedDbSdkStorage;

#[cfg(all(target_arch = "wasm32", feature = "sqlite"))]
pub use sqlite_wasm_impl::SqliteWasmSdkStorage;
