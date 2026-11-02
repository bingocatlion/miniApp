use serde::{Deserialize, Serialize};

/// Transport endpoint information bound to a device-level P2P peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pEndpointInfo {
    /// Transport endpoint identifier, for example an iroh endpoint id.
    pub endpoint_id: String,
    /// Connection ticket or encoded addressing material for the endpoint.
    pub endpoint_ticket: String,
    /// Relay URL used when direct transport is unavailable.
    pub relay_url: String,
    /// Candidate direct addresses for LAN or direct WAN connectivity.
    pub direct_addrs: Vec<String>,
    /// Last update timestamp in milliseconds.
    pub updated_at: i64,
    /// Whether this endpoint only supports relay mode, normally for Web/WASM.
    pub web_relay_only: bool,
}
