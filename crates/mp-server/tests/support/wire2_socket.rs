//! Production WebSocket and Noise fixtures shared by the backend acceptance contracts.

use actix_web::{web, App, HttpRequest};
use actix_web_actors::ws;
use awc::ws::{Frame, Message as WsMessage};
use chrono::{Duration as TimeDelta, Utc};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use im_protocol::wire2::{self, ClientEndpoint, ClientEvent, ClientHandshakeConfig, SessionHandle};
use jsonwebtoken::{encode, EncodingKey, Header};
use mp_server::messaging::{
    connection_adapter::{ConnectionAdapterConfig, WsConnectionHandler},
    connection_manager::ConnectionManager,
    protocol_server::ProtocolServer,
};
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionScope, DatabaseManager, NewAuthRefreshSessionEntity,
};
use mp_server::services::{auth::Claims, message_auth::MessageAuthService};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

/// Creates a real access credential backed by a persisted refresh authorization.
pub(super) async fn issue_test_login(
    repository: &dyn AuthRefreshSessionRepository,
    scope: &AuthSessionScope,
) -> String {
    let now = Utc::now();
    let expiry = now + TimeDelta::hours(1);
    repository
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id,
            token_hash: scope.auth_session_id.simple().to_string(),
            token_prefix: "test-login".into(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: expiry,
        })
        .await
        .unwrap();
    let secret = std::env::var("JWT_SECRET").unwrap_or_else(|_| "default-secret".into());
    encode(
        &Header::default(),
        &Claims {
            sub: scope.user_id.to_string(),
            tenant_id: scope.tenant_id.to_string(),
            app_id: scope.app_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id.to_string(),
            exp: expiry.timestamp(),
            iat: now.timestamp(),
            token_type: "access".into(),
        },
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .unwrap()
}

/// Creates the message authorization service used by local gateway fixtures.
async fn socket_authorizer() -> Arc<MessageAuthService> {
    use casbin::CoreApi;

    let policy = casbin::DefaultModel::from_str(
        "[request_definition]\nr = sub, obj\n[policy_definition]\np = sub, obj\n\
         [policy_effect]\ne = some(where (p.eft == allow))\n[matchers]\nm = r.sub == p.sub && r.obj == p.obj",
    )
    .await
    .unwrap();
    Arc::new(MessageAuthService::new(Arc::new(
        casbin::Enforcer::new(policy, casbin::MemoryAdapter::default())
            .await
            .unwrap(),
    )))
}

/// Registers the same catalogued gateway as the deployed IM process.
pub(super) async fn register_public_gateway(
    protocol: &mut ProtocolServer,
    db: Arc<DatabaseManager>,
) {
    register_public_gateway_with_connections(protocol, db, Arc::new(ConnectionManager::new()))
        .await;
}

/// Registers the gateway with the same connection manager used by the WebSocket fixture.
pub(super) async fn register_public_gateway_with_connections(
    protocol: &mut ProtocolServer,
    db: Arc<DatabaseManager>,
    connections: Arc<ConnectionManager>,
) {
    let config = mp_server::config::AppConfig::default();
    let files = Arc::new(tokio::sync::RwLock::new(
        mp_server::services::FileService::new(
            mp_server::storage::create_storage_backend(&config.filesystem),
            config.filesystem,
            db.file_repository(),
            None,
        ),
    ));
    protocol.initialize().await.unwrap();
    protocol.integrate_with_actix_state(connections, socket_authorizer().await);
    protocol
        .register_gateway_handlers(
            db.clone(),
            db.chat_repository(),
            db.chat_participant_repository(),
            db.matchmaking_repository(),
            db.feed_interaction_repository(),
            db.message_repository(),
            db.contact_repository(),
            db.dialog_repository(),
            db.user_repository(),
            db.channel_repository(),
            db.channel_participant_repository(),
            db.join_request_repository(),
            db.forum_topic_repository(),
            files,
        )
        .await
        .unwrap();
}

/// Starts the production WebSocket adapter on a test listener.
pub(super) async fn start_socket_server(protocol: Arc<ProtocolServer>) -> actix_test::TestServer {
    start_socket_server_with_connections(protocol, Arc::new(ConnectionManager::new())).await
}

/// Starts the production WebSocket adapter with the gateway's online connection view.
pub(super) async fn start_socket_server_with_connections(
    protocol: Arc<ProtocolServer>,
    connections: Arc<ConnectionManager>,
) -> actix_test::TestServer {
    let authorizer = socket_authorizer().await;
    actix_test::start(move || {
        let protocol = Arc::clone(&protocol);
        let connections = Arc::clone(&connections);
        let authorizer = Arc::clone(&authorizer);
        App::new().service(
            web::resource(vec!["/ws", "/ws/integrated"]).route(web::get().to(
                move |req: HttpRequest, payload: web::Payload| {
                    let handler = WsConnectionHandler::new(
                        None,
                        ConnectionAdapterConfig::default(),
                        Arc::clone(&protocol),
                        Arc::clone(&connections),
                        Arc::clone(&authorizer),
                    );
                    async move { ws::start(handler, &req, payload) }
                },
            )),
        )
    })
}

/// Serves the actual Wire2 WebSocket route behind a certificate trusted by the SDK test process.
pub(super) async fn start_tls_socket_server(
    protocol: Arc<ProtocolServer>,
    tls: rustls::ServerConfig,
) -> (
    String,
    actix_web::dev::ServerHandle,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let authorizer = socket_authorizer().await;
    let connections = Arc::new(ConnectionManager::new());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("wss://{}/ws", listener.local_addr().unwrap());
    let server = actix_web::HttpServer::new(move || {
        let protocol = protocol.clone();
        let connections = connections.clone();
        let authorizer = authorizer.clone();
        App::new().route(
            "/ws",
            web::get().to(move |req: HttpRequest, payload: web::Payload| {
                let handler = WsConnectionHandler::new(
                    None,
                    ConnectionAdapterConfig::default(),
                    protocol.clone(),
                    connections.clone(),
                    authorizer.clone(),
                );
                async move { ws::start(handler, &req, payload) }
            }),
        )
    })
    .workers(1)
    .listen_rustls_0_23(listener, tls)
    .unwrap()
    .run();
    let handle = server.handle();
    (endpoint, handle, actix_web::rt::spawn(server))
}

/// Reads a binary frame while allowing transport-level WebSocket control frames.
pub(super) async fn read_binary<S, E>(socket: &mut S) -> actix_web::web::Bytes
where
    S: Stream<Item = Result<Frame, E>> + Unpin,
    E: std::fmt::Debug,
{
    timeout(Duration::from_secs(4), async {
        loop {
            match socket.next().await.expect("connected WebSocket").unwrap() {
                Frame::Binary(bytes) => return bytes,
                Frame::Ping(_) | Frame::Pong(_) => {}
                other => panic!("unexpected WebSocket frame {other:?}"),
            }
        }
    })
    .await
    .expect("Wire2 frame in time")
}

/// Completes Noise XK and returns its first session state.
pub(super) async fn open_wire<S, E>(
    socket: &mut S,
    config: ClientHandshakeConfig,
    auth: wire2::control::ClientAuth,
) -> (u8, SessionHandle)
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let (status, _, session) = open_wire_with_state(socket, config, auth).await;
    (status, session)
}

/// Completes Noise XK and returns the full first session response for resume and denial checks.
pub(super) async fn open_wire_with_state<S, E>(
    socket: &mut S,
    config: ClientHandshakeConfig,
    auth: wire2::control::ClientAuth,
) -> (u8, wire2::control::SessionState, SessionHandle)
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let (mut endpoint, init) = ClientEndpoint::connect(config, auth).unwrap();
    socket.send(WsMessage::Binary(init.into())).await.unwrap();
    loop {
        let (event, outbound) = endpoint.on_frame(&read_binary(socket).await).unwrap();
        for frame in outbound {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        if let ClientEvent::Messages(messages) = event {
            if let Some((status, state)) =
                messages.iter().find_map(wire2::auth::decode_session_state)
            {
                return (
                    status,
                    state,
                    endpoint.session().expect("negotiated Noise session"),
                );
            }
        }
    }
}
