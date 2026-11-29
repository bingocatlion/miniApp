use super::*;
use crate::protocol::connection::{Wire2ConnectionHost, Wire2TransportEvent};
use crate::protocol::rpc::Wire2RpcDispatcher;
use crate::protocol::websocket::registry;
use actix_web::{web, App, HttpRequest, HttpServer};
use awc::ws::{Frame, Message};
use futures_util::{SinkExt, StreamExt};
use im_protocol::protocol::{api_response, ApiMethodId, ApiRequest};
use im_protocol::server::session_auth::{
    AuthFuture, AuthenticatedIdentity, SessionAuthenticator, Wire2SessionAuth,
};
use im_protocol::server::{InMemoryServerStorage, MessageServer, RpcHandler, ServerConfig};
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::ClientAuth;
use im_protocol::wire2::keys::x25519_public;
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::resume::ResumeGate;
use im_protocol::wire2::{
    device_id_for_static_key, uk, ClientEndpoint, ClientEvent, ClientHandshakeConfig,
    DefaultAcceptPolicy, PinnedServerKey, ServerEndpoint, ServerKeySet, SessionHandle,
    TransportKind, WireMessage,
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

struct FixtureGateway {
    auth: Arc<Wire2SessionAuth>,
    server: RwLock<MessageServer<InMemoryServerStorage>>,
    cleanup: SocketCleanup,
}

struct FixtureConnection<'a> {
    gateway: &'a FixtureGateway,
    link: &'a Wire2WebSocketLink,
    output: &'a Recipient<Wire2SocketOutput>,
    outbound: &'a mpsc::UnboundedSender<Vec<u8>>,
    binding: &'a mut registry::Wire2SocketBinding,
}

#[async_trait]
impl Wire2WebSocketHost for FixtureGateway {
    fn cleanup(&self) -> &SocketCleanup {
        &self.cleanup
    }

    async fn input(
        &self,
        link: &Wire2WebSocketLink,
        data: &[u8],
        outbound: &mpsc::UnboundedSender<Vec<u8>>,
        output: &Recipient<Wire2SocketOutput>,
    ) {
        let mut state = link.state.lock().await;
        let Wire2Socket { channel, binding } = &mut *state;
        let mut connection = FixtureConnection {
            gateway: self,
            link,
            output,
            outbound,
            binding,
        };
        channel
            .receive(&link.connection_id, data, outbound, &mut connection)
            .await;
    }

    async fn disconnected(&self, link: &Wire2WebSocketLink) {
        let state = link.state.lock().await;
        registry::detach(&self.server, &link.connection_id, &state.channel, || {
            self.auth.clone()
        })
        .await;
    }
}

#[async_trait]
impl Wire2ConnectionHost for FixtureConnection<'_> {
    async fn endpoint(&self) -> ServerEndpoint {
        ServerEndpoint::new(
            Arc::new(ServerKeySet::single_active(SERVER_KEY, now_us() - 1)),
            Arc::new(DefaultAcceptPolicy::default()),
            TransportKind::Wss,
            RekeyPolicy::default(),
        )
    }

    fn session_auth(&self) -> Arc<Wire2SessionAuth> {
        self.gateway.auth.clone()
    }

    fn requires_platform_credentials(&self) -> bool {
        false
    }

    fn unavailable_methods(&self) -> &'static [u32] {
        &[]
    }

    async fn register_pending(&mut self, device: i64, session: &SessionHandle) {
        registry::register_pending(
            &self.gateway.server,
            &self.link.metadata,
            &self.link.connection_id,
            self.outbound,
            device,
            session,
        )
        .await
        .unwrap();
    }

    async fn install_identity(
        &mut self,
        identity: &AuthenticatedIdentity,
        session: &SessionHandle,
        gate: Option<ResumeGate>,
    ) -> Result<(), String> {
        self.link
            .metadata
            .write()
            .await
            .authenticate_wire2(identity, identity.user_id)?;
        self.binding
            .bind(
                &self.gateway.server,
                &self.link.metadata,
                self.outbound,
                session,
                gate,
            )
            .await?;
        Ok(())
    }

    async fn dispatch(
        &self,
        message: WireMessage,
        session: &SessionHandle,
        identity: Option<&AuthenticatedIdentity>,
    ) {
        let runtime_ids = self.link.metadata.read().await.protocol_runtime_ids();
        Wire2RpcDispatcher::new(
            &self.gateway.server,
            &self.link.connection_id,
            self.outbound,
        )
        .dispatch(message, session, identity, runtime_ids, &())
        .await;
    }

    fn notify(&self, event: Wire2TransportEvent) {
        self.output.do_send(event.into());
    }
}

/// Runs encrypted unary RPC and cleans up a socket on a real independent TCP listener.
#[test]
fn should_serve_and_close_a_wire2_socket_without_the_platform_host() {
    actix::System::new().block_on(async {
        let mut message_server = MessageServer::new(
            Arc::new(InMemoryServerStorage::new()),
            ServerConfig::default(),
        );
        message_server
            .rpc_server_mut()
            .register_handler(Box::new(Probe));
        let gateway = Arc::new(FixtureGateway {
            auth: Arc::new(Wire2SessionAuth::new(Arc::new(FixtureAuthority))),
            server: RwLock::new(message_server),
            cleanup: SocketCleanup::new(tokio::runtime::Handle::current()),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/wire2", listener.local_addr().unwrap());
        let app_gateway = gateway.clone();
        let server = HttpServer::new(move || {
            App::new()
                .app_data(web::Data::new(app_gateway.clone()))
                .route(
                    "/wire2",
                    web::get().to(
                        |req: HttpRequest,
                         payload: web::Payload,
                         gateway: web::Data<Arc<FixtureGateway>>| async move {
                            super::super::upgrade(&req, payload, |peer| {
                                Wire2WebSocket::new(
                                    peer,
                                    Duration::from_secs(10),
                                    Duration::from_secs(20),
                                    gateway.get_ref().clone(),
                                )
                            })
                        },
                    ),
                )
        })
        .workers(1)
        .disable_signals()
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        actix_web::rt::spawn(server);

        tokio::time::timeout(Duration::from_secs(5), async {
            let (_, mut socket) = awc::Client::new().ws(url).connect().await.unwrap();
            let (mut client, init) = ClientEndpoint::connect(
                ClientHandshakeConfig {
                    server_key: PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
                    app_ref: "socket-fixture".into(),
                    client_build: "websocket-contract".into(),
                    transport: TransportKind::Wss,
                    client_static_private: CLIENT_KEY,
                    offer: Default::default(),
                    rekey: RekeyPolicy::default(),
                },
                ClientAuth {
                    access_token: "socket-fixture".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            socket.send(Message::Binary(init.into())).await.unwrap();
            let Frame::Binary(reply) = socket.next().await.unwrap().unwrap() else {
                panic!("expected Noise reply")
            };
            let (_, finish) = client.on_frame(&reply).unwrap();
            socket
                .send(Message::Binary(finish.into_iter().next().unwrap().into()))
                .await
                .unwrap();
            let Frame::Binary(reply) = socket.next().await.unwrap().unwrap() else {
                panic!("expected sealed SESSION")
            };
            client.on_frame(&reply).unwrap();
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
        })
        .await
        .unwrap();

        handle.stop(true).await;
        assert!(gateway.cleanup.drain(Duration::from_secs(1)).await);
        let device = device_id_for_static_key(&x25519_public(&CLIENT_KEY));
        assert!(gateway
            .server
            .read()
            .await
            .get_device_context(device)
            .is_none());
    });
}
