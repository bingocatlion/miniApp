//! Shared infrastructure interfaces for platform services.

pub mod cache;
#[cfg(feature = "redis-runtime")]
pub mod redis_runtime;
