//! wire2 transport security basics (ADR-0019): Noise_XK_25519_ChaChaPoly_SHA256 handshake, AEAD records,
//! fragmentation, rekey announcement and tamper detection — using the sans-IO endpoints only.
//!
//! Replaces the retired AES-IGE example (raw X25519 output used as an AES key without KDF or MAC).
//!
//! Run: `cargo run -p im-protocol --features client --example encryption_basic`

use mp_im_protocol::wire2::control::{ClientAuth, ClientOffer};
use mp_im_protocol::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use mp_im_protocol::wire2::noise::RekeyPolicy;
use mp_im_protocol::wire2::session::DefaultAcceptPolicy;
use mp_im_protocol::wire2::{
    ClientEndpoint, ClientHandshakeConfig, Fields, ServerEndpoint, ServerEvent, TransportKind,
    WireMessage,
};
use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server_private = [0x11u8; 32];
    let now = mp_im_protocol::wire2::channel::now_us();
    let keys = Arc::new(ServerKeySet::single_active(server_private, now - 1));
    let pinned = PinnedServerKey::from_public(x25519_public(&server_private));
    println!("server key_id = {}", hex::encode(pinned.key_id));

    let mut server = ServerEndpoint::new(
        keys,
        Arc::new(DefaultAcceptPolicy::default()),
        TransportKind::Wss,
        RekeyPolicy::default(),
    );
    let small_rekey = RekeyPolicy {
        max_records: 4,
        ..RekeyPolicy::default()
    };
    let (mut client, hs_init) = ClientEndpoint::connect(
        ClientHandshakeConfig {
            server_key: pinned,
            app_ref: "app_demo".into(),
            client_build: "encryption_basic".into(),
            transport: TransportKind::Wss,
            client_static_private: [0x22u8; 32],
            offer: ClientOffer::default(),
            rekey: small_rekey,
        },
        ClientAuth {
            access_token: "demo-token".into(),
            ..Default::default()
        },
    )?;
    let (_, hs_resp) = server.on_frame(&hs_init, now).map_err(|f| f.error)?;
    let (_, hs_finish) = client.on_frame(&hs_resp[0])?;
    let (event, _) = server.on_frame(&hs_finish[0], now).map_err(|f| f.error)?;
    let ServerEvent::Established {
        session: server_session,
        device_id,
        auth,
        ..
    } = event
    else {
        unreachable!()
    };
    println!(
        "handshake: 3 frames, device_id={device_id}, access token delivered in msg3: {}",
        !auth.access_token.is_empty()
    );

    let client_session = client.session().expect("established");
    server_session.set_authenticated(true);
    for i in 1..=6u64 {
        let body = vec![b'x'; if i == 6 { 200_000 } else { 64 }];
        let frames = client_session.seal(&WireMessage::new(
            Fields::Request {
                request_id: i,
                method_id: 0x545c_d15a,
                deadline_ms: 15_000,
            },
            body,
        ))?;
        let mut got = 0;
        for f in &frames {
            got += server_session.open(f)?.messages.len();
        }
        println!(
            "request {i}: {} record(s) on the wire, {got} message(s) delivered",
            frames.len()
        );
    }

    let mut forged = client_session.seal(&WireMessage::new(
        Fields::Cancel { request_id: 1 },
        Vec::new(),
    ))?;
    let last = forged[0].len() - 1;
    forged[0][last] ^= 0x80;
    match server_session.open(&forged[0]) {
        Err(e) => println!("tampered record rejected: {e}"),
        Ok(_) => return Err("tampered record accepted".into()),
    }
    Ok(())
}
