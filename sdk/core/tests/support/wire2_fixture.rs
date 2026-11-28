use std::sync::Arc;

use im_protocol::client::{ClientConfig, WireClientConfig};
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use im_protocol::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::session::DefaultAcceptPolicy;
use im_protocol::wire2::{ServerEndpoint, TransportKind};
use mp_sdk_core::im::{adapter::ProtocolClientRuntime, transport::manager::TransportConfig};

const SERVER_KEY: [u8; 32] = [0x51; 32];
pub(super) const FIXTURE_APP_ID: i64 = 91;
pub(super) const FIXTURE_APP_REF: &str = "test-host";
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
    connect_fixture_client_with_transport(
        TransportConfig {
            server_url: url,
            ..Default::default()
        },
        device_key,
    )
    .await
}

/// Opens an authenticated fixture runtime with the supplied connection attempt budget.
pub(super) async fn connect_fixture_client_with_transport(
    transport: TransportConfig,
    device_key: [u8; 32],
) -> ProtocolClientRuntime {
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        transport,
        ClientConfig {
            wire: Some(fixture_wire_config(device_key)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    runtime.set_app_id(FIXTURE_APP_ID).unwrap();
    runtime.client().start().await.unwrap();
    runtime
}

/// Builds the Wire2 profile pinned to the loopback server and bound to this device.
pub(super) fn fixture_wire_config(device_key: [u8; 32]) -> WireClientConfig {
    let mut wire = WireClientConfig::new(
        PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
        FIXTURE_APP_REF,
    );
    wire.static_private_key = Some(device_key);
    wire.access_token = Some(FIXTURE_TOKEN.into());
    wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
    wire
}
