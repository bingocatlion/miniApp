//! Wire2 account authentication over loopback WebSockets.

use std::sync::Arc;

use futures::{SinkExt, StreamExt};
use im_protocol::{
    client::{ClientConfig, ConnectionState},
    wire2::{
        auth::{
            authenticate_error_message, authenticate_response_message, credentials_rejected,
            decode_authenticate_request, device_ref, pending_auth_message, session_message,
            CREDENTIALS_REJECTED,
        },
        channel::now_us,
        control::{session_state, AuthenticateResponse, SessionState},
        device_id_for_static_key,
        keys::x25519_public,
        ServerEvent,
    },
    ProtocolError,
};
use mp_sdk_core::im::{
    adapter::ProtocolClientRuntime,
    transport::manager::{TransportConfig, TransportState},
};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message as WsMessage};

use super::wire2_fixture::{
    fixture_endpoint, fixture_wire_config, FIXTURE_APP_ID, FIXTURE_APP_REF,
};

const INITIAL_RESUME: [u8; 32] = [0x71; 32];
const UPDATED_RESUME: [u8; 32] = [0x72; 32];

struct TestAccount {
    account_ref: String,
    device_key: [u8; 32],
    initial_token: String,
    refreshed_token: String,
    initial_expiry: i64,
    refreshed_expiry: i64,
}

impl TestAccount {
    /// Defines a fixture account and the credentials it accepts for one device key.
    fn new(user_id: i64, device_key: [u8; 32], token_suffix: &str) -> Self {
        let initial_expiry = now_us() + 900_000_000;
        Self {
            account_ref: format!("acct_{user_id}"),
            device_key,
            initial_token: format!("test-initial-{token_suffix}"),
            refreshed_token: format!("test-refresh-{token_suffix}"),
            initial_expiry,
            refreshed_expiry: initial_expiry + 60_000_000,
        }
    }

    /// Opens the SDK transport with the given msg3 credential.
    async fn open(&self, url: &str, token: &str) -> ProtocolClientRuntime {
        let mut wire = fixture_wire_config(self.device_key);
        wire.access_token = Some(token.into());
        let runtime = ProtocolClientRuntime::connect_with_client_config(
            TransportConfig {
                server_url: url.into(),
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
        runtime
    }

    /// Serves initial authentication and typed renewal on one Noise channel.
    async fn serve(&self, listener: &TcpListener) {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        let mut endpoint = fixture_endpoint(true);
        let mut state = SessionState {
            account_ref: self.account_ref.clone(),
            session_expires_at_us: self.initial_expiry,
            resume_token: INITIAL_RESUME.to_vec(),
            ..Default::default()
        };

        while let Some(Ok(WsMessage::Binary(frame))) = socket.next().await {
            let (event, frames) = endpoint.on_frame(&frame, now_us()).unwrap();
            for frame in frames {
                socket.send(WsMessage::Binary(frame.into())).await.unwrap();
            }
            let (session, replies) = match event {
                ServerEvent::Offered { .. } => continue,
                ServerEvent::Established {
                    session,
                    auth,
                    app_ref,
                    client_static,
                    device_id,
                } => {
                    assert_eq!(app_ref, FIXTURE_APP_REF);
                    assert_eq!(client_static, x25519_public(&self.device_key));
                    state.device_ref = device_ref(device_id);
                    let reply = if auth.access_token == self.initial_token {
                        session.set_authenticated(true);
                        session_message(session_state::AUTHENTICATED, &state)
                    } else {
                        pending_auth_message(&state.device_ref, Some(credentials_rejected()))
                    };
                    (session, vec![reply])
                }
                ServerEvent::Messages(messages) => {
                    let session = endpoint.session().unwrap();
                    let mut replies = Vec::new();
                    for message in messages {
                        let (id, request) = decode_authenticate_request(&message).unwrap();
                        assert_eq!(request.device_ref, state.device_ref);
                        if request.access_token == self.refreshed_token {
                            state.session_expires_at_us = self.refreshed_expiry;
                            state.resume_token = UPDATED_RESUME.to_vec();
                            replies.push(authenticate_response_message(
                                id,
                                &AuthenticateResponse {
                                    account_ref: self.account_ref.clone(),
                                    session_expires_at_us: state.session_expires_at_us,
                                },
                            ));
                            replies.push(session_message(session_state::AUTHENTICATED, &state));
                        } else {
                            replies.push(authenticate_error_message(id, &credentials_rejected()));
                        }
                    }
                    (session, replies)
                }
            };
            for reply in replies {
                for frame in session.seal(&reply).unwrap() {
                    socket.send(WsMessage::Binary(frame.into())).await.unwrap();
                }
            }
        }
    }
}

/// Checks the same device with an invalid first credential, a valid first credential and renewals.
pub(super) async fn verify_authentication(user_id: i64, device_key: [u8; 32], token_suffix: &str) {
    let account = TestAccount::new(user_id, device_key, token_suffix);
    let invalid_token = format!("test-invalid-{token_suffix}");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let serve = async {
        account.serve(&listener).await;
        account.serve(&listener).await;
    };
    let authenticate = async {
        let rejected = account.open(&url, &invalid_token).await;
        let client = rejected.client();
        assert!(matches!(
            client.start().await,
            Err(ProtocolError::HandshakeFailed(reason)) if reason.contains(CREDENTIALS_REJECTED)
        ));
        assert!(matches!(
            client.get_connection_state(),
            ConnectionState::Error(_)
        ));
        let noise_device_id = client.get_device_id().unwrap();
        assert!(client.authenticated_account_device_refs().is_none());
        assert!(client.envelope_cache_identity().is_none());
        assert!(
            client.authenticated_session().await.is_err(),
            "rejected credential exposed an authenticated session"
        );
        rejected.disconnect().await.unwrap();

        let runtime = account.open(&url, &account.initial_token).await;
        let client = runtime.client();
        client.start().await.unwrap();
        let initial_session = client.authenticated_session().await.unwrap();
        assert_eq!(initial_session.device_id, noise_device_id);
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );
        let identity = (account.account_ref.clone(), device_ref(noise_device_id));
        assert_eq!(
            client.authenticated_account_device_refs(),
            Some(identity.clone())
        );
        assert_eq!(client.resume_token(), Some(INITIAL_RESUME.to_vec()));
        let channel = client.session_handle().unwrap();
        runtime.start_receive_loop();

        let expect = credentials_rejected();
        assert!(matches!(
            client.reauthenticate(&invalid_token).await,
            Err(ProtocolError::RpcError { code, message })
                if code == expect.code && message == expect.safe_message
        ));
        assert_eq!(
            client.authenticated_session().await.unwrap(),
            initial_session
        );
        assert_eq!(client.resume_token(), Some(INITIAL_RESUME.to_vec()));
        assert_eq!(
            client
                .reauthenticate(&account.refreshed_token)
                .await
                .unwrap(),
            account.refreshed_expiry
        );
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );
        assert_eq!(
            client.authenticated_session().await.unwrap(),
            initial_session
        );
        assert_eq!(client.authenticated_account_device_refs(), Some(identity));
        assert_eq!(client.resume_token(), Some(UPDATED_RESUME.to_vec()));
        assert!(Arc::ptr_eq(
            &channel.session,
            &client.session_handle().unwrap().session
        ));
        runtime.disconnect().await.unwrap();
    };
    tokio::join!(serve, authenticate);
}

/// Checks live device identity across three independently authorized bearer lifetimes.
pub(super) async fn verify_device_management(user_id: i64, device_key: [u8; 32]) {
    let current = TestAccount::new(user_id, device_key, "first-device");
    let mut other_key = device_key;
    other_key[1] ^= 1;
    let other = TestAccount::new(user_id, other_key, "second-device");
    let accounts = [&current, &current, &other];
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let serve = async {
        for account in accounts {
            account.serve(&listener).await;
        }
    };
    let connect_and_close = async {
        let mut observations = Vec::new();
        for (index, account) in accounts.into_iter().enumerate() {
            let runtime = account.open(&url, &account.initial_token).await;
            let client = runtime.client();
            let public_key = x25519_public(&account.device_key);
            assert_eq!(client.static_public_key(), public_key);
            assert_eq!(client.get_device_id(), None);
            assert!(client.authenticated_account_device_refs().is_none());

            client.start().await.unwrap();
            let device_id = device_id_for_static_key(&public_key);
            let identity = (account.account_ref.clone(), device_ref(device_id));
            assert_eq!(client.get_device_id(), Some(device_id));
            assert_eq!(client.authenticated_account_device_refs(), Some(identity));
            assert_eq!(
                client.authenticated_session().await.unwrap().device_id,
                device_id
            );
            observations.push(device_id);

            if index != 0 {
                runtime.start_receive_loop();
            }
            runtime.disconnect().await.unwrap();
            assert_eq!(
                runtime.connection_state().await,
                TransportState::Disconnected
            );
            assert_eq!(
                client.get_connection_state(),
                ConnectionState::Disconnected,
                "explicitly closed transport still advertises its Wire2 session as active"
            );
            assert!(client.authenticated_account_device_refs().is_none());
            assert!(client.authenticated_session().await.is_err());
            assert!(client.envelope_cache_identity().is_none());
            assert!(client.session_handle().is_none());
            assert!(client.resume_token().is_none());
            assert_eq!(client.static_public_key(), public_key);
            assert_eq!(client.get_device_id(), Some(device_id));
            runtime.disconnect().await.unwrap();
        }
        assert_eq!(observations[0], observations[1]);
        assert_ne!(observations[0], observations[2]);
    };
    tokio::join!(serve, connect_and_close);
}
