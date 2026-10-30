//! Cross-platform time helpers.
//!
//! On wasm32-unknown-unknown, std::time::SystemTime/Instant are not implemented
//! and will panic at runtime. Use web_time equivalents instead.

#[cfg(not(target_arch = "wasm32"))]
pub use std::time::{Instant, SystemTime, UNIX_EPOCH};
#[cfg(target_arch = "wasm32")]
pub use web_time::{Instant, SystemTime, UNIX_EPOCH};
// Duration is safe to use from std on all targets.
pub use std::time::Duration;
