//! Idempotent writes (`reliable-processing` spec「幂等键接收」「幂等重放与冲突」「并发重复请求只执行一次」,
//! `_conventions/api-conventions.md` §4, f2 group 9).
//!
//! - [`key`]: record identity and saved response.
//! - [`request`]: `request_id` sources and the normalized `request_hash` (task 9.2).
//! - [`lookup`]: store trait and the replay / 3900 / execute decision (task 9.2).
//! - [`store`]: `mp_platform.idempotency_key` reads and writes (task 9.1).
//!
//! The HTTP side (scope middleware and handler decorator) is `surfaces::idempotent`.
//!
//! Lives in mp-server during the F period (design D3: copy the backend whole, split crates in P1); it moves to
//! `mp-infra::idempotency` with the crate split (`services/mp-server.md` §1).

pub mod key;
pub mod lookup;
pub mod request;
#[cfg(feature = "diesel-backend")]
pub mod store;

pub use key::{IdempotencyKey, StoredResponse, IDEMPOTENCY_TTL_SECS};
pub use lookup::{Decision, IdempotencyDeps, IdempotencyStore};
pub use request::{fingerprint, Fingerprint};
