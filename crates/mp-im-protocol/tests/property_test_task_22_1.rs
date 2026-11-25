//! Property Test for Task 22.1: Handshake Response Property (wire2)
//!
//! **Feature: message-client-server, Property 10: Handshake Response Property**
//! **Validates: Requirements 3.2**
//!
//! For any valid HS_INIT (any device static key, app ref and client build), the server's key-manager endpoint
//! answers with an HS_RESP frame that carries only `e` and an AEAD payload (no key material in plaintext), and
//! the handshake completes. Replaces the retired ECDH ClientHello/ServerHello property, which asserted that the
//! ServerHello carried the 32-byte symmetric key in plaintext (the defect wire2 removes).

#[cfg(feature = "server")]
mod support;

#[cfg(feature = "server")]
mod tests {
    use super::support;
    use mp_im_protocol::server::{
        InMemoryServerStorage, MessageServer, ServerConfig, ServerKeyManager,
    };
    use mp_im_protocol::wire2::control::ClientAuth;
    use mp_im_protocol::wire2::frame::{decode_frame, FrameType};
    use mp_im_protocol::wire2::keys::ServerKeySet;
    use mp_im_protocol::wire2::{ClientEndpoint, ServerEvent, TransportKind};
    use proptest::prelude::*;
    use std::sync::Arc;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn prop_handshake_response(
            client_static in prop::array::uniform32(any::<u8>()),
            app in "[a-z0-9]{3,20}",
            build in "[a-zA-Z0-9./ ]{1,100}",
        ) {
            let km = ServerKeyManager::new(ServerKeySet::single_active(support::SERVER_KEY, support::now_us() - 1));
            let server = MessageServer::with_key_manager(Arc::new(InMemoryServerStorage::new()), ServerConfig::default(), km);
            let mut cfg = support::client_config(client_static);
            cfg.app_ref = format!("app_{app}");
            cfg.client_build = build;
            let (mut client, init) = ClientEndpoint::connect(cfg, ClientAuth { access_token: "secret-token".into(), ..Default::default() }).unwrap();
            let mut endpoint = server.key_manager().endpoint(TransportKind::Wss);
            let (event, out) = endpoint.on_frame(&init, support::now_us()).unwrap();
            let offered = matches!(event, ServerEvent::Offered { .. });
            prop_assert!(offered);
            prop_assert_eq!(out.len(), 1);
            let resp = decode_frame(&out[0], &Default::default()).unwrap();
            prop_assert_eq!(resp.frame_type, FrameType::HsResp);
            prop_assert!(resp.body.len() >= 48, "e(32) + AEAD tag(16)");
            prop_assert!(!out[0].windows(32).any(|w| w == support::SERVER_KEY), "no server private key in the response");
            let (_, finish) = client.on_frame(&out[0]).unwrap();
            prop_assert!(!finish[0].windows(12).any(|w| w == b"secret-token"), "msg3 encrypts the access token");
            let (event, _) = endpoint.on_frame(&finish[0], support::now_us()).unwrap();
            match event {
                ServerEvent::Established { auth, device_id, .. } => {
                    prop_assert_eq!(auth.access_token, "secret-token");
                    prop_assert_eq!(device_id, mp_im_protocol::wire2::device_id_for_static_key(&mp_im_protocol::wire2::keys::x25519_public(&client_static)));
                }
                other => prop_assert!(false, "expected Established, got {:?}", other),
            }
        }
    }
}
