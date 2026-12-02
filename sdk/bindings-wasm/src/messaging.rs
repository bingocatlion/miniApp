#[path = "messaging_impl/mod.rs"]
mod messaging_impl;

pub use messaging_impl::*;
#[cfg(all(feature = "host", target_arch = "wasm32"))]
pub(crate) use messaging_impl::{encode_outbox_status, envelope_history};
