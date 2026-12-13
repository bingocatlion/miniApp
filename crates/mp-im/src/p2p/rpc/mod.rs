//! RPC decoders and handlers for peer, mailbox and call methods.

#[cfg(feature = "postgres")]
pub mod p2p_call_device_key_handlers;
pub mod p2p_call_handlers;
pub mod p2p_mailbox_handlers;
pub mod p2p_peer_handlers;
