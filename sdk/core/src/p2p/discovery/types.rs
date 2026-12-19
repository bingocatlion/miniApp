use im_protocol::protocol::{P2pDiscoveryAdvertisement, P2pDiscoveryCapability, P2pEndpointInfo};
use serde::{Deserialize, Serialize};

/// Default UDP multicast endpoint used by native LAN discovery.
pub const DEFAULT_DISCOVERY_MULTICAST_ADDR: &str = "239.255.42.99:45455";

/// SDK P2P LAN discovery runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pDiscoveryConfig {
    pub enabled: bool,
    pub advertise_interval_ms: u64,
    pub peer_ttl_ms: u64,
    pub multicast_addr: String,
    pub max_packet_bytes: usize,
}

impl Default for P2pDiscoveryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            advertise_interval_ms: 5_000,
            peer_ttl_ms: 30_000,
            multicast_addr: DEFAULT_DISCOVERY_MULTICAST_ADDR.to_string(),
            max_packet_bytes: 8 * 1024,
        }
    }
}

/// Stable identity for one discovered device inside an app scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct P2pDiscoveryPeerKey {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
}

impl P2pDiscoveryPeerKey {
    /// Build a discovery cache key from app/account/device identity.
    pub const fn new(app_id: i64, account_id: i64, device_id: i64) -> Self {
        Self {
            app_id,
            account_id,
            device_id,
        }
    }
}

/// Current SDK snapshot for one LAN-discovered peer.
#[derive(Debug, Clone, PartialEq)]
pub struct P2pDiscoveryPeer {
    pub key: P2pDiscoveryPeerKey,
    pub advertisement: P2pDiscoveryAdvertisement,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
}

impl P2pDiscoveryPeer {
    /// Return endpoint info if the advertisement carries it.
    pub fn endpoint(&self) -> &P2pEndpointInfo {
        self.advertisement
            .endpoint
            .as_ref()
            .expect("P2pDiscoveryPeer must contain endpoint info")
    }

    /// Return peer capability if the advertisement carries it.
    pub fn capability(&self) -> Option<&P2pDiscoveryCapability> {
        self.advertisement.capability.as_ref()
    }
}

/// State transition produced by inserting or expiring a LAN advertisement.
#[expect(
    clippy::large_enum_variant,
    reason = "Preserves the public event payload types"
)]
#[derive(Debug, Clone, PartialEq)]
pub enum P2pDiscoveryCacheEvent {
    Discovered {
        peer: P2pDiscoveryPeer,
    },
    EndpointChanged {
        old_peer: P2pDiscoveryPeer,
        new_peer: P2pDiscoveryPeer,
    },
    CapabilityChanged {
        peer: P2pDiscoveryPeer,
        capability: P2pDiscoveryCapability,
    },
    Expired {
        peer: P2pDiscoveryPeer,
        reason: String,
    },
    IgnoredDifferentApp {
        app_id: i64,
    },
    Noop,
}

/// SDK-local update payload used before FFI conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pSdkLocalUpdate {
    pub kind: String,
    pub payload_json: String,
}
