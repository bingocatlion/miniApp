use std::sync::Arc;

use im_protocol::client::{ClientConfig, WireClientConfig};
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use im_protocol::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::session::DefaultAcceptPolicy;
use im_protocol::wire2::{ServerEndpoint, TransportKind};
use mp_sdk_core::im::{adapter::ProtocolClientRuntime, transport::manager::TransportConfig};
use mp_sdk_core::platform_adapter::TransportType;

const SERVER_KEY: [u8; 32] = [0x51; 32];
pub(super) const FIXTURE_APP_ID: i64 = 91;
pub(super) const FIXTURE_TOKEN: &str = "test-token";

/// Opens a Wire2 server endpoint with the key pinned by the local test client.
pub(super) fn fixture_endpoint(select_envelope: bool) -> ServerEndpoint {
    ServerEndpoint::new(
        Arc::new(ServerKeySet::single_active(
            SERVER_KEY,
            im_protocol::wire2::channel::now_us() - 1,
        )),
        Arc::new(DefaultAcceptPolicy {
            capabilities: if select_envelope {
                vec![MESSAGE_ENVELOPE_V2.into()]
            } else {
                vec![]
            },
            ..Default::default()
        }),
        TransportKind::Wss,
        RekeyPolicy::default(),
    )
}

/// Connects an authenticated production runtime with the fixture's app and device key.
pub(super) async fn connect_fixture_client(
    url: String,
    device_key: [u8; 32],
) -> ProtocolClientRuntime {
    let mut wire = WireClientConfig::new(
        PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
        "test-host",
    );
    wire.static_private_key = Some(device_key);
    wire.access_token = Some(FIXTURE_TOKEN.into());
    wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        TransportConfig {
            server_url: url,
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        },
        ClientConfig {
            wire: Some(wire),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    runtime.set_app_id(FIXTURE_APP_ID).unwrap();
    runtime.client().start().await.unwrap();
    runtime
}
