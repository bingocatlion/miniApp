//! 清理子系统实现入口。

mod backend;
pub mod coordinator;
pub mod executor;
pub mod recovery;
pub mod scanner;
pub mod scheduler;

pub use backend::from_backend;
