//! Shared adapters for Updates storage contracts.

#[cfg(feature = "postgres")]
mod cleanup_pg;
pub mod counter_cache;
#[cfg(feature = "postgres")]
pub mod diesel_pg_backend;
#[cfg(feature = "postgres")]
pub mod diesel_unified_backend;
#[cfg(feature = "postgres")]
mod journal_pg;
pub mod memory;
#[cfg(feature = "redis-cache")]
pub mod redis_counter;
#[cfg(feature = "redis-cache")]
pub mod redis_seq_queue;
#[cfg(feature = "scylla-backend")]
pub mod scylla_backend;
pub mod storage;
