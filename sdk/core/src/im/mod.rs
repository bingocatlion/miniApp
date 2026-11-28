//! IM client runtime (feature `im`).
//!
//! f6 design D8 target layout: `im/{client, sync/, adapter, transport/, dialog, session, outbox,
//! credentials}`. f6 task 2.4 starts it with [`sync`]; the remaining upstream IM modules
//! (`messaging_client`, `im_protocol_adapter`, `transport/`, ...) are still at the crate root
//! behind `im` and move here with f6 group 9.

#[cfg(feature = "updates")]
pub mod app_runtime;
pub mod credentials;
#[cfg(all(feature = "updates", not(target_arch = "wasm32")))]
mod outbox;
pub mod sync;
