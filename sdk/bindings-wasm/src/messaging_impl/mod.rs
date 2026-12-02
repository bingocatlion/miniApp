//! Split messaging wasm bindings implementation assembled from domain files.

/// Placeholder for the denied uk-sdk-crypto WASM machine (UX-60); see module docs.
mod crypto_unavailable;
pub(crate) mod envelope_history;

include!("runtime_state.rs");
include!("messaging_queries_a.rs");
include!("messaging_queries_b.rs");
include!("protocol_e2ee.rs");
include!("client.rs");
include!("tests.rs");
