//! Shared adapters for Updates storage contracts.

pub mod counter_cache;
pub mod memory;
#[cfg(feature = "redis-cache")]
pub mod redis_counter;
#[cfg(feature = "redis-cache")]
pub mod redis_seq_queue;
