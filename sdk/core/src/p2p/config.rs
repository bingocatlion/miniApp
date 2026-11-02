use serde::{Deserialize, Serialize};

use super::discovery::P2pDiscoveryConfig;

/// P2P subsystem configuration.
///
/// The foundation phase keeps P2P disabled by default. Later phases extend
/// this type with mailbox, discovery, relay, sync-space, and call options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pConfig {
    /// Whether the SDK should allow starting the local P2P service.
    #[serde(default)]
    pub enabled: bool,
    /// Time-to-live in seconds for encrypted WebRTC call signaling envelopes.
    #[serde(default = "default_call_signal_ttl_seconds")]
    pub call_signal_ttl_seconds: i64,
    /// SDK-local LAN discovery options.
    #[serde(default)]
    pub discovery: P2pDiscoveryConfig,
}

impl P2pConfig {
    /// Create an enabled P2P configuration for tests and explicit app opt-in.
    pub fn enabled() -> Self {
        Self {
            enabled: true,
            call_signal_ttl_seconds: default_call_signal_ttl_seconds(),
            discovery: P2pDiscoveryConfig::default(),
        }
    }
}

impl Default for P2pConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            call_signal_ttl_seconds: default_call_signal_ttl_seconds(),
            discovery: P2pDiscoveryConfig::default(),
        }
    }
}

fn default_call_signal_ttl_seconds() -> i64 {
    60
}
