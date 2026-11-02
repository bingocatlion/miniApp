//! SDK-side P2P LAN discovery domain.
//!
//! This module keeps LAN peer discovery local to the SDK. Network backends feed
//! advertisements into the cache; consumers observe the resulting im-protocol
//! updates or SDK-local JSON events.

mod cache;
mod codec;
mod event;
#[cfg(not(target_arch = "wasm32"))]
mod native_udp;
#[cfg(target_arch = "wasm32")]
mod noop_wasm;
mod service;
mod types;

pub use cache::P2pDiscoveryCache;
pub use codec::{decode_discovery_packet, encode_discovery_packet, DISCOVERY_PACKET_MAGIC};
pub use event::{discovery_event_to_sdk_update_json, discovery_event_to_uk_updates};
#[cfg(not(target_arch = "wasm32"))]
pub use native_udp::{NativeUdpP2pDiscoveryBackend, NativeUdpP2pDiscoveryConfig};
#[cfg(target_arch = "wasm32")]
pub use noop_wasm::WasmNoopP2pDiscoveryBackend;
pub use service::{P2pDiscoveryBackend, P2pDiscoveryBackendEvent, P2pDiscoveryService};
pub use types::{
    P2pDiscoveryCacheEvent, P2pDiscoveryConfig, P2pDiscoveryPeer, P2pDiscoveryPeerKey,
    P2pSdkLocalUpdate, DEFAULT_DISCOVERY_MULTICAST_ADDR,
};
