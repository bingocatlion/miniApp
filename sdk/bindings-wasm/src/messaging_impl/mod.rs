//! Split messaging wasm bindings implementation assembled from domain files.

/// Placeholder for the denied uk-sdk-crypto WASM machine (UX-60); see module docs.
mod crypto_unavailable;
pub(crate) mod envelope_history;

include!("runtime_state.rs");
include!("messaging_queries_a.rs");
include!("messaging_queries_b.rs");
include!("protocol_e2ee.rs");
include!("public_users.rs");
#[cfg(feature = "p2p")]
include!("p2p_mailbox.rs");
#[cfg(feature = "p2p")]
include!("p2p_call_events.rs");
#[cfg(feature = "p2p")]
include!("p2p_call_directory.rs");
#[cfg(feature = "p2p")]
include!("p2p_call.rs");
include!("client.rs");
include!("tests.rs");
