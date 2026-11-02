//! Idempotent writes (`reliable-processing` spec「幂等键接收」「幂等重放与冲突」「并发重复请求只执行一次」,
//! `_conventions/api-conventions.md` §4, f2 group 9).
//!
//! - [`store`]: `mp_platform.idempotency_key` reads and writes (task 9.1).
//!
//! Lives in mp-server during the F period (design D3: copy the backend whole, split crates in P1); it moves to
//! `mp-infra::idempotency` with the crate split (`services/mp-server.md` §1).

pub mod store;

pub use store::{IdempotencyKey, StoredResponse, IDEMPOTENCY_TTL_SECS};
