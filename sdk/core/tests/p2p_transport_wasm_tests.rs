// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
#![cfg(target_arch = "wasm32")]

use mp_sdk_core::p2p::{MockP2pTransport, P2pTransport, P2pTransportCapability};

#[test]
fn wasm_transport_reports_relay_only_capability_boundary() {
    let transport = MockP2pTransport::default();

    assert_eq!(
        transport.capability(),
        P2pTransportCapability {
            direct_p2p_supported: false,
            relay_supported: true,
            lan_discovery_supported: false,
            background_listen_supported: false,
            web_relay_only: true,
        }
    );
}
