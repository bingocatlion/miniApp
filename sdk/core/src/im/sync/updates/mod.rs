//! Updates 子模块 — SDK Updates 同步系统
//!
//! 本模块实现 Updates 同步协议客户端处理，包括：
//! - pts/qts/seq 状态管理与持久化
//! - 空洞检测与 getDifference 触发
//! - 本地数据库存储（消息、会话、群组、联系人）
//! - updatesTooLong 处理
//! - 统一更新回调（SdkUpdate + UpdateListener）
//! - 异步持久化请求队列

pub mod backend;
pub mod channel_poller;
pub mod config;
mod dialog_pin;
mod dialog_snapshot;
mod dialog_unread;
mod envelope_history;
mod envelope_reset;
mod envelope_sync;
pub mod factory;
mod group_timeline;
pub mod hole_manager;
pub mod migration;
#[cfg(not(target_arch = "wasm32"))]
pub mod native_storage;
pub mod pending_queue;
pub mod persistent_request;
pub mod qts_confirmer;
#[cfg(not(target_arch = "wasm32"))]
pub mod redb_storage;
pub mod storage;
#[cfg(test)]
mod storage_contract_tests;
pub mod sync_manager;
pub mod types;
pub mod update_applier;
#[cfg(target_arch = "wasm32")]
pub mod wasm_storage;

// Re-exports
pub use backend::UpdatesStorageBackend;
pub use config::UpdatesConfig;
pub(crate) use envelope_sync::private_peer;
pub use factory::UpdatesStorageFactory;
pub use storage::UpdatesStorage;
pub use sync_manager::{RpcTimeoutChecker, UpdatesSyncManager};
pub use types::*;
