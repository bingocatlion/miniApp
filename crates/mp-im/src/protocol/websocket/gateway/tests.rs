use super::*;
use actix_web::{http::header, App, HttpServer};
use awc::ws::{Frame, Message};
use futures_util::{SinkExt, StreamExt};
use im_protocol::protocol::{api_response, ApiMethodId, ApiRequest};
use im_protocol::server::session_auth::{AuthFuture, AuthenticatedIdentity, SessionAuthenticator};
use im_protocol::server::{InMemoryServerStorage, RpcHandler, ServerConfig, ServerKeyManager};
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::{error_code, session_state, ClientAuth};
use im_protocol::wire2::keys::x25519_public;
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::{
    device_id_for_static_key, uk, ClientEndpoint, ClientEvent, ClientHandshakeConfig,
    PinnedServerKey, ServerKeySet, SignedKeySet, TransportKind, WireReason,
};
use im_protocol::{ProtocolResult, RpcContext};
use std::net::TcpListener;
use uuid::Uuid;

const SERVER_KEY: [u8; 32] = [0x71; 32];
const CLIENT_KEY: [u8; 32] = [0x72; 32];

struct FixtureAuthority;

impl SessionAuthenticator for FixtureAuthority {
    fn verify_access_token<'a>(&'a self, token: &'a str) -> AuthFuture<'a, AuthenticatedIdentity> {
        Box::pin(async move {
            assert_eq!(token, "socket-fixture");
            Ok(AuthenticatedIdentity {
                user_id: 42,
                device_id: device_id_for_static_key(&x25519_public(&CLIENT_KEY)),
                session_id: 4,
                app_id: 7,
                tenant_id: Uuid::from_u128(11).to_string(),
                auth_session_id: Uuid::from_u128(12).to_string(),
                ..Default::default()
            })
        })
    }
}

struct Probe;

impl RpcHandler for Probe {
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiHelpGetconfig as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn handle(&self, context: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        assert_eq!(context.user_id(), Some(42));
        assert_eq!(context.app_id(), Some(7));
        Ok(vec![7])
    }
}

/// Runs encrypted unary RPC and cleans up a socket on a real independent TCP listener.
#[test]
fn should_serve_and_close_a_wire2_socket_without_the_platform_host() {
    actix::System::new().block_on(async {
        let mut message_server = MessageServer::with_key_manager(
            Arc::new(InMemoryServerStorage::new()),
            ServerConfig::default(),
            ServerKeyManager::new(ServerKeySet::single_active(SERVER_KEY, now_us() - 1)),
        );
        message_server
            .rpc_server_mut()
            .register_handler(Box::new(Probe));
        let root = ed25519_dalek::SigningKey::from_bytes(&[0x31; 32]);
        let document = message_server.key_manager().signed_key_set(7, &root);
        let gateway = Arc::new(
            Wire2WebSocketGateway::new(
                message_server,
                Arc::new(Wire2SessionAuth::new(Arc::new(FixtureAuthority))),
                tokio::runtime::Handle::current(),
                Wire2WebSocketConfig::default(),
            )
            .with_signed_keyset(serde_json::to_string(&document).unwrap()),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let url = format!("ws://{address}/ws/integrated");
        let keyset_url = format!("http://{address}/v2/wire/keyset");
        let app_gateway = gateway.clone();
        let server = HttpServer::new(move || {
            App::new()
                .app_data(web::Data::from(app_gateway.clone()))
                .configure(Wire2WebSocketGateway::<InMemoryServerStorage>::configure)
        })
        .workers(1)
        .disable_signals()
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        actix_web::rt::spawn(server);

        tokio::time::timeout(Duration::from_secs(5), async {
            let client = awc::Client::new();
            let mut reply = client.get(keyset_url.as_str()).send().await.unwrap();
            assert_eq!(reply.status().as_u16(), 200);
            assert_eq!(
                reply.headers().get(header::CACHE_CONTROL).unwrap(),
                "public, max-age=300"
            );
            let etag = reply.headers().get(header::ETAG).unwrap().clone();
            let signed: SignedKeySet = reply.json().await.unwrap();
            let pinned = signed
                .select_active(&root.verifying_key(), now_us())
                .unwrap();
            assert_eq!(
                pinned,
                PinnedServerKey::from_public(x25519_public(&SERVER_KEY))
            );
            let cached = client
                .get(keyset_url.as_str())
                .insert_header((header::IF_NONE_MATCH, etag))
                .send()
                .await
                .unwrap();
            assert_eq!(cached.status().as_u16(), 304);

            let connect = |client_static_private, auth| {
                let url = &url;
                let pinned = pinned.clone();
                async move {
                    let (_, mut socket) = awc::Client::new().ws(url).connect().await.unwrap();
                    let (mut client, init) = ClientEndpoint::connect(
                        ClientHandshakeConfig {
                            server_key: pinned,
                            app_ref: "socket-fixture".into(),
                            client_build: "websocket-contract".into(),
                            transport: TransportKind::Wss,
                            client_static_private,
                            offer: Default::default(),
                            rekey: RekeyPolicy::default(),
                        },
                        auth,
                    )
                    .unwrap();
                    socket.send(Message::Binary(init.into())).await.unwrap();
                    let Frame::Binary(reply) = socket.next().await.unwrap().unwrap() else {
                        panic!("expected Noise reply")
                    };
                    let (_, finish) = client.on_frame(&reply).unwrap();
                    for frame in finish {
                        socket.send(Message::Binary(frame.into())).await.unwrap();
                    }
                    let Frame::Binary(reply) = socket.next().await.unwrap().unwrap() else {
                        panic!("expected sealed SESSION")
                    };
                    let (ClientEvent::Messages(messages), _) = client.on_frame(&reply).unwrap()
                    else {
                        panic!("expected SESSION message")
                    };
                    let (status, _) = messages
                        .iter()
                        .find_map(im_protocol::wire2::auth::decode_session_state)
                        .expect("session state");
                    (socket, client, status)
                }
            };
            let (mut socket, mut client, status) = connect(
                CLIENT_KEY,
                ClientAuth {
                    access_token: "socket-fixture".into(),
                    ..Default::default()
                },
            )
            .await;
            assert_eq!(status, session_state::AUTHENTICATED);
            let session = client.session().unwrap();
            session.set_authenticated(true);
            let request = ApiRequest {
                request_id: 15,
                method_id: ApiMethodId::ApiHelpGetconfig as i32,
                app_id: 7,
                ..Default::default()
            };
            let frames = session.seal(&uk::request_message(1, &request, 0)).unwrap();
            for frame in frames {
                socket.send(Message::Binary(frame.into())).await.unwrap();
            }
            let Frame::Binary(reply) = socket.next().await.unwrap().unwrap() else {
                panic!("expected encrypted RPC response")
            };
            let (ClientEvent::Messages(messages), _) = client.on_frame(&reply).unwrap() else {
                panic!("expected RPC response")
            };
            let response = uk::decode_response(&messages[0]).unwrap();
            assert_eq!(response.request_id, 15);
            assert_eq!(response.result, Some(api_response::Result::Data(vec![7])));

            socket.send(Message::Text("legacy".into())).await.unwrap();
            let Frame::Close(Some(reason)) = socket.next().await.unwrap().unwrap() else {
                panic!("expected a protocol close")
            };
            assert_eq!(reason.code, awc::ws::CloseCode::Protocol);
            assert_eq!(
                reason.description.as_deref(),
                Some(WireReason::WireUnexpectedFrame.name())
            );

            let (mut pending_socket, mut pending, status) =
                connect([0x73; 32], ClientAuth::default()).await;
            assert_eq!(status, session_state::PENDING_AUTH);
            let session = pending.session().unwrap();
            for (index, method) in [
                ApiMethodId::ApiMatchmakingCreate,
                ApiMethodId::ApiBotsGetbotcommands,
                ApiMethodId::ApiE2eeGetdevices,
                ApiMethodId::ApiMessagesSendencrypted,
                ApiMethodId::ApiBotsAddpreviewmedia,
                ApiMethodId::ApiStickersCreatestickerset,
                ApiMethodId::ApiMessagesGetsavedgifs,
                ApiMethodId::ApiMessagesGetstickerset,
                ApiMethodId::ApiContactsAcceptcontact,
                ApiMethodId::ApiFeedBindMessage,
            ]
            .into_iter()
            .enumerate()
            {
                let request = ApiRequest {
                    request_id: index as i64 + 1,
                    method_id: method as i32,
                    ..Default::default()
                };
                for frame in session
                    .seal(&uk::request_message(index as u64 + 1, &request, 5_000))
                    .unwrap()
                {
                    pending_socket
                        .send(Message::Binary(frame.into()))
                        .await
                        .unwrap();
                }
                let Frame::Binary(reply) = pending_socket.next().await.unwrap().unwrap() else {
                    panic!("expected encrypted error for {method:?}")
                };
                let (ClientEvent::Messages(messages), _) = pending.on_frame(&reply).unwrap() else {
                    panic!("expected RPC error for {method:?}")
                };
                assert_eq!(
                    uk::decode_status(&messages[0]).unwrap().code,
                    error_code::METHOD_NOT_SUPPORTED
                );
            }
            pending_socket.send(Message::Close(None)).await.unwrap();
        })
        .await
        .unwrap();

        handle.stop(true).await;
        assert!(gateway.drain(Duration::from_secs(1)).await);
        let device = device_id_for_static_key(&x25519_public(&CLIENT_KEY));
        assert!(gateway
            .message_server()
            .read()
            .await
            .get_device_context(device)
            .is_none());
    });
}
