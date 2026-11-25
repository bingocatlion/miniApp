//! Shared wire2 test support: an established client/server session pair over the public sans-IO endpoints.
#![allow(dead_code)]

use mp_im_protocol::wire2::control::{ClientAuth, ClientOffer};
use mp_im_protocol::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use mp_im_protocol::wire2::noise::RekeyPolicy;
use mp_im_protocol::wire2::session::DefaultAcceptPolicy;
use mp_im_protocol::wire2::{
    ClientEndpoint, ClientHandshakeConfig, ServerEndpoint, ServerEvent, SessionHandle,
    TransportKind,
};
use std::sync::Arc;

/// Server static key used by the test pairs.
pub const SERVER_KEY: [u8; 32] = [0x21; 32];

/// Current UTC µs.
pub fn now_us() -> i64 {
    mp_im_protocol::wire2::channel::now_us()
}

/// Client handshake config pinned to [`SERVER_KEY`].
pub fn client_config(client_static: [u8; 32]) -> ClientHandshakeConfig {
    ClientHandshakeConfig {
        server_key: PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
        app_ref: "app_test".into(),
        client_build: "im-protocol-tests".into(),
        transport: TransportKind::Wss,
        client_static_private: client_static,
        offer: ClientOffer {
            push_window: 256,
            ..Default::default()
        },
        rekey: RekeyPolicy::default(),
    }
}

/// Server endpoint with [`SERVER_KEY`].
pub fn server_endpoint() -> ServerEndpoint {
    let keys = Arc::new(ServerKeySet::single_active(SERVER_KEY, now_us() - 1));
    ServerEndpoint::new(
        keys,
        Arc::new(DefaultAcceptPolicy::default()),
        TransportKind::Wss,
        RekeyPolicy::default(),
    )
}

/// Established pair: (client session, server session, device id the server derived).
pub fn session_pair(client_static: [u8; 32]) -> (SessionHandle, SessionHandle, i64) {
    let (mut client, init) =
        ClientEndpoint::connect(client_config(client_static), ClientAuth::default())
            .expect("HS_INIT");
    let mut server = server_endpoint();
    let (_, resp) = server.on_frame(&init, now_us()).expect("HS_INIT accepted");
    let (_, finish) = client.on_frame(&resp[0]).expect("HS_RESP accepted");
    let (event, _) = server
        .on_frame(&finish[0], now_us())
        .expect("HS_FINISH accepted");
    let ServerEvent::Established {
        session, device_id, ..
    } = event
    else {
        panic!("not established")
    };
    // models a channel whose credential the server adapter already verified (wire2-spec §11); PENDING_AUTH
    // channels only reach the wire allowlist and are covered by the wire2 unit tests
    session.set_authenticated(true);
    (
        client.session().expect("client session"),
        session,
        device_id,
    )
}
