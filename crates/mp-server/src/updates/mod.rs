//! Updates 模块骨架（Phase 0 / P15-5）。
//!
//! 当前目标：
//! - 提供可编译的模块边界与类型定义；
//! - 先迁移 `updates.getState` 到 `UpdatesManager`；
//! - 保持现有 `messaging/update_state.rs` 行为不变。

pub mod backends;
pub mod backlog;
pub mod cleanup;
pub mod config;
pub mod config_center;
pub mod event_bus;
pub mod manager;
pub mod migration;
pub mod perf;
pub mod push;
pub mod write;

pub use mp_im::updates::{computation, traits, types};
