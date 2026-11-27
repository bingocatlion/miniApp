//! T-P2-02 server acceptance through PostgreSQL, the leased worker and an actual Wire2 WebSocket.

use super::{pg_test_db, send_with, Base, RECIPIENT, SENDER};
use actix_web::{web, App, HttpRequest};
use actix_web_actors::ws;
use awc::ws::{Frame, Message as WsMessage};
use chrono::{Duration as TimeDelta, Utc};
use diesel::r2d2::{ConnectionManager as PgManager, Pool};
use diesel::PgConnection;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use im_protocol::protocol::{
    api_response, dialog, input_dialog_peer, messages_dialogs, messages_messages,
    messages_peer_dialogs, uk_message, uk_update, uk_updates, updates_difference, ApiMethodId,
    ApiRequest, InputDialogPeer, InputDialogPeerCtor, MessagesGetDialogsRequest,
    MessagesGetDialogsResponse, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesGetPeerDialogsRequest, MessagesGetPeerDialogsResponse, SyncState,
    UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse, UpdatesGetStateResponse,
};
use im_protocol::server::InMemoryServerStorage;
use im_protocol::wire2::{
    self, control::MESSAGE_ENVELOPE_V2, uk, ClientEndpoint, ClientEvent, ClientHandshakeConfig,
    DefaultAcceptPolicy, Fields, SessionHandle, TransportKind, WireMessage,
};
use jsonwebtoken::{encode, EncodingKey, Header};
use mp_server::messaging::{
    connection_adapter::{ConnectionAdapterConfig, WsConnectionHandler},
    connection_manager::ConnectionManager,
    device_ready::{DeviceReady, DeviceReadyHook, DeviceReadyHooks},
    message_ops_handlers::{
        MessagesGetDialogsHandler, MessagesGetHistoryHandler, MessagesGetPeerDialogsHandler,
        MessagesSendMessageHandler,
    },
    protocol_server::{ProtocolServer, ProtocolServerConfig},
    protocol_storage::SharedServerStorage,
    push_bridge::ConnectionManagerPushBridge,
    updates_handlers::{UpdatesGetDifferenceHandler, UpdatesGetStateHandler},
};
use mp_server::repository::diesel_impl::{
    DieselAuthRefreshSessionRepository, DieselChannelParticipantRepository,
    DieselChannelRepository, DieselChatParticipantRepository, DieselChatRepository,
    DieselDialogRepository, DieselMessageRepository, DieselTenantAppMappingRepository,
};
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionScope, NewAuthRefreshSessionEntity,
};
use mp_server::services::{
    auth::{AuthService, Claims},
    message_auth::MessageAuthService,
};
use mp_server::worker::{lease, Worker, WorkerCtx};
use prost::Message;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct WelcomeHook {
    sender: Base,
    handler: MessagesSendMessageHandler,
    calls: Mutex<Vec<(Uuid, i64, i32)>>,
}

#[async_trait::async_trait]
impl DeviceReadyHook for WelcomeHook {
    /// Identifies the application callback registered solely by this acceptance test.
    fn name(&self) -> &'static str {
        "acceptance-welcome"
    }

    /// Sends through the legacy PLAIN handler and simulates one retry after commit.
    async fn on_device_ready(&self, event: &DeviceReady) -> Result<(), String> {
        assert_eq!(event.app_id, self.sender.app_id);
        assert_eq!(event.tenant_id.to_string(), pg_test_db::DEFAULT_TEST_TENANT);
        assert_eq!(event.user_id, RECIPIENT);
        let random_id = event.welcome_random_id();
        let message_id = send_with(
            &self.handler,
            &self.sender,
            SENDER,
            super::user_peer(event.user_id),
            "welcome after first sync",
            random_id,
        )
        .map_err(|error| error.to_string())?;
        let mut calls = self.calls.lock().unwrap();
        calls.push((event.auth_session_id, random_id, message_id));
        if calls.len() == 1 {
            return Err("acceptance retry after committed welcome".into());
        }
        Ok(())
    }
}

/// Creates a real access credential backed by a persisted refresh authorization.
pub(super) async fn issue_test_login(
    repository: &DieselAuthRefreshSessionRepository,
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

/// Starts the production WebSocket adapter on a test listener.
pub(super) async fn start_socket_server(protocol: Arc<ProtocolServer>) -> actix_test::TestServer {
    use casbin::CoreApi;

    let policy = casbin::DefaultModel::from_str(
        "[request_definition]\nr = sub, obj\n[policy_definition]\np = sub, obj\n\
         [policy_effect]\ne = some(where (p.eft == allow))\n[matchers]\nm = r.sub == p.sub && r.obj == p.obj",
    )
    .await
    .unwrap();
    let authorizer = Arc::new(MessageAuthService::new(Arc::new(
        casbin::Enforcer::new(policy, casbin::MemoryAdapter::default())
            .await
            .unwrap(),
    )));
    let connections = Arc::new(ConnectionManager::new());
    actix_test::start(move || {
        let protocol = Arc::clone(&protocol);
        let connections = Arc::clone(&connections);
        let authorizer = Arc::clone(&authorizer);
        App::new().route(
            "/ws",
            web::get().to(move |req: HttpRequest, payload: web::Payload| {
                let handler = WsConnectionHandler::new(
                    None,
                    ConnectionAdapterConfig::default(),
                    Arc::clone(&protocol),
                    Arc::clone(&connections),
                    Arc::clone(&authorizer),
                );
                async move { ws::start(handler, &req, payload) }
            }),
        )
    })
}

/// Reads a binary frame while allowing transport-level WebSocket control frames.
async fn read_binary<S, E>(socket: &mut S) -> actix_web::web::Bytes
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

/// Completes Noise XK and waits for the server's authenticated session frame.
async fn authenticate_wire<S, E>(
    socket: &mut S,
    config: ClientHandshakeConfig,
    access_token: String,
) -> SessionHandle
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    use wire2::control::{session_state, ClientAuth};

    let (mut endpoint, init) = ClientEndpoint::connect(
        config,
        ClientAuth {
            access_token,
            ..Default::default()
        },
    )
    .unwrap();
    socket.send(WsMessage::Binary(init.into())).await.unwrap();
    loop {
        let (event, outbound) = endpoint.on_frame(&read_binary(socket).await).unwrap();
        for frame in outbound {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        if let ClientEvent::Messages(messages) = event {
            if let Some((status, _)) = messages.iter().find_map(wire2::auth::decode_session_state) {
                assert_eq!(status, session_state::AUTHENTICATED);
                return endpoint.session().expect("verified Noise session");
            }
        }
    }
}

/// Sends an RPC and returns its response together with any live pushes received before it.
async fn rpc<S, E, T>(
    socket: &mut S,
    channel: &SessionHandle,
    request: ApiRequest,
) -> (T, Vec<WireMessage>)
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
    T: Message + Default,
{
    let id = request.request_id as u64;
    let frames = channel
        .seal(&uk::request_message(id, &request, 10_000))
        .unwrap();
    for frame in frames {
        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
    }
    let mut pushes = Vec::new();
    loop {
        let opened = channel.open(&read_binary(socket).await).unwrap();
        for frame in opened.outbound {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        for message in opened.messages {
            match message.fields {
                Fields::Push { .. } => pushes.push(message),
                Fields::Response { request_id, .. } if request_id == id => {
                    let response = uk::decode_response(&message).unwrap();
                    let Some(api_response::Result::Data(data)) = response.result else {
                        panic!("RPC did not succeed: {response:?}");
                    };
                    return (T::decode(data.as_slice()).unwrap(), pushes);
                }
                _ => panic!("unexpected Wire2 message {message:?}"),
            }
        }
    }
}

/// Reads the pre-sync message through the historical RPCs on the same connection.
async fn check_historical_welcome<S, E>(
    socket: &mut S,
    channel: &SessionHandle,
    app_id: i64,
    id: i32,
) where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let (dialogs, live): (MessagesGetDialogsResponse, _) = rpc(
        socket,
        channel,
        ApiRequest {
            request_id: 3,
            app_id,
            method_id: ApiMethodId::ApiMessagesGetdialogs as i32,
            params: MessagesGetDialogsRequest {
                limit: 10,
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        },
    )
    .await;
    assert!(live.is_empty());
    let Some(messages_dialogs::Kind::MessagesDialogs(list)) = dialogs.result.unwrap().kind else {
        panic!("expected one complete dialog list");
    };
    let [entry] = list.dialogs.as_slice() else {
        panic!("expected one private dialog");
    };
    assert!(matches!(&entry.kind, Some(dialog::Kind::Dialog(d)) if d.top_message == id));
    let [top] = list.messages.as_slice() else {
        panic!("expected one top message");
    };
    assert!(
        matches!(&top.kind, Some(uk_message::Kind::MessageZymix(message))
        if message.id == id && message.payload == "welcome before first sync")
    );

    let (history, live): (MessagesGetHistoryResponse, _) = rpc(
        socket,
        channel,
        ApiRequest {
            request_id: 4,
            app_id,
            method_id: ApiMethodId::ApiMessagesGethistory as i32,
            params: MessagesGetHistoryRequest {
                peer: Some(super::user_peer(SENDER)),
                limit: 10,
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        },
    )
    .await;
    assert!(live.is_empty());
    let Some(messages_messages::Kind::MessagesMessages(page)) = history.result.unwrap().kind else {
        panic!("expected one complete history page");
    };
    assert_eq!(page.messages, std::slice::from_ref(top));

    let (past_end, live): (MessagesGetDialogsResponse, _) = rpc(
        socket,
        channel,
        ApiRequest {
            request_id: 5,
            app_id,
            method_id: ApiMethodId::ApiMessagesGetdialogs as i32,
            params: MessagesGetDialogsRequest {
                offset_peer: Some(super::user_peer(SENDER)),
                limit: 10,
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        },
    )
    .await;
    assert!(live.is_empty());
    let Some(messages_dialogs::Kind::MessagesDialogsSlice(past_end)) =
        past_end.result.unwrap().kind
    else {
        panic!("expected a legacy tail page with its total");
    };
    assert_eq!(past_end.count, 1);
    assert!(past_end.dialogs.is_empty());

    let (selected, live): (MessagesGetPeerDialogsResponse, _) = rpc(
        socket,
        channel,
        ApiRequest {
            request_id: 6,
            app_id,
            method_id: ApiMethodId::ApiMessagesGetpeerdialogs as i32,
            params: MessagesGetPeerDialogsRequest {
                session_ref: None,
                peers: vec![InputDialogPeer {
                    kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                        InputDialogPeerCtor {
                            peer: Some(super::user_peer(SENDER)),
                        },
                    )),
                }],
            }
            .encode_to_vec(),
            ..Default::default()
        },
    )
    .await;
    assert!(live.is_empty());
    assert!(selected.state.is_some());
    assert!(selected.items.is_empty());
    let Some(messages_peer_dialogs::Kind::MessagesPeerDialogs(selected)) =
        selected.result.unwrap().kind
    else {
        panic!("expected a legacy welcome projection for the requested peer");
    };
    assert_eq!(selected.messages, std::slice::from_ref(top));
}

/// An old message belongs to the baseline, while each login's welcome advances PTS exactly once.
#[actix_rt::test]
async fn should_publish_the_same_welcome_through_push_and_difference_once_per_login() {
    let (fixture, url) = Base::with_database_url("device_ready_welcome");
    let tenant_id: Uuid = pg_test_db::DEFAULT_TEST_TENANT.parse().unwrap();
    fixture.exec(&format!(
        "INSERT INTO public.tenants (id, name, domain)
         VALUES ('{tenant_id}', 'Welcome', 'welcome.example') ON CONFLICT DO NOTHING"
    ));
    let app_id = fixture.app_id;
    let app_url = format!(
        "{url}{}options=-c%20role%3Dab_im_app",
        if url.contains('?') { '&' } else { '?' }
    );
    let im_pool = Pool::builder()
        .max_size(4)
        .build(PgManager::<PgConnection>::new(app_url))
        .unwrap();
    let sender = Base {
        pool: im_pool.clone(),
        manager: fixture.manager.clone(),
        app_id,
    };
    let hook = Arc::new(WelcomeHook {
        handler: sender.send_message_handler(),
        sender,
        calls: Mutex::new(Vec::new()),
    });
    let mut hooks = DeviceReadyHooks::default();
    hooks.register_device_ready_hook(hook.clone()).unwrap();
    let runner = hooks.into_worker();
    let holder = "welcome-acceptance";
    let fencing = lease::acquire(
        &mut fixture.pool.get().unwrap(),
        runner.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let worker = WorkerCtx {
        pool: fixture.pool.clone(),
        name: runner.name(),
        domain: runner.domain(),
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    };

    let refresh = Arc::new(DieselAuthRefreshSessionRepository::new(
        fixture.pool.clone(),
    ));
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut protocol = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
        .await
        .unwrap();
    protocol.set_auth_service(Arc::new(
        AuthService::new().with_refresh_session_repository(refresh.clone()),
    ));
    protocol.set_device_profile_pool(im_pool.clone());
    let pinned = {
        let mut message = protocol.message_server().write().await;
        let keys = message.key_manager();
        keys.set_accept_policy(Arc::new(DefaultAcceptPolicy {
            capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
            ..Default::default()
        }));
        let pinned = keys.pinned_key().unwrap();
        let router = message.rpc_server_mut();
        router.register_handler(Box::new(
            UpdatesGetStateHandler::new(fixture.manager.clone())
                .with_envelope_pool(im_pool.clone()),
        ));
        router.register_handler(Box::new(
            UpdatesGetDifferenceHandler::new(fixture.manager.clone())
                .with_envelope_pool(im_pool.clone()),
        ));
        let chats = Arc::new(DieselChatRepository::new(im_pool.clone()));
        let chat_members = Arc::new(DieselChatParticipantRepository::new(im_pool.clone()));
        let channels = Arc::new(DieselChannelRepository::new(im_pool.clone()));
        let channel_members = Arc::new(DieselChannelParticipantRepository::new(im_pool.clone()));
        let messages = Arc::new(DieselMessageRepository::new(im_pool.clone()));
        let apps = Arc::new(DieselTenantAppMappingRepository::new(im_pool.clone()));
        let dialog_repo = Arc::new(DieselDialogRepository::new(im_pool));
        router.register_handler(Box::new(MessagesGetDialogsHandler::new(
            dialog_repo.clone(),
            chats.clone(),
            channels.clone(),
            channel_members.clone(),
            messages.clone(),
            apps.clone(),
        )));
        router.register_handler(Box::new(MessagesGetPeerDialogsHandler::new(
            dialog_repo,
            chats.clone(),
            chat_members.clone(),
            channels.clone(),
            channel_members.clone(),
            messages.clone(),
            apps.clone(),
        )));
        router.register_handler(Box::new(MessagesGetHistoryHandler::new(
            chats,
            chat_members,
            channels,
            channel_members,
            messages,
            apps,
        )));
        pinned
    };
    let bridge = Arc::new(ConnectionManagerPushBridge::new(Arc::clone(
        protocol.message_server(),
    )));
    let consumer = fixture
        .manager
        .build_event_consumer()
        .unwrap()
        .with_push_delivery(bridge);
    let socket_server = start_socket_server(Arc::new(protocol)).await;
    let private_key = [0x55; 32];
    let device_id = wire2::device_id_for_static_key(&wire2::keys::x25519_public(&private_key));
    let config = ClientHandshakeConfig {
        server_key: pinned,
        app_ref: "app_welcome_test".into(),
        client_build: "device-ready-acceptance".into(),
        transport: TransportKind::Wss,
        client_static_private: private_key,
        offer: wire2::control::ClientOffer {
            capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
            ..Default::default()
        },
        rekey: Default::default(),
    };

    let mut authorized = Vec::new();
    for login in 1..=2 {
        let scope = AuthSessionScope {
            tenant_id,
            app_id,
            user_id: RECIPIENT,
            device_id,
            protocol_session_id: login,
            auth_session_id: Uuid::new_v4(),
        };
        let token = issue_test_login(&refresh, &scope).await;
        let (_, mut socket) = awc::Client::new()
            .ws(socket_server.url("/ws"))
            .connect()
            .await
            .unwrap();
        let channel = authenticate_wire(&mut socket, config.clone(), token).await;
        let historical = if login == 1 {
            let id = send_with(
                &hook.handler,
                &hook.sender,
                SENDER,
                super::user_peer(RECIPIENT),
                "welcome before first sync",
                8193,
            )
            .unwrap();
            assert!(consumer.consume_once_async(32).await > 0);
            Some(id)
        } else {
            None
        };
        let (state, early_pushes): (UpdatesGetStateResponse, _) = rpc(
            &mut socket,
            &channel,
            ApiRequest {
                request_id: 1,
                app_id,
                method_id: ApiMethodId::ApiUpdatesGetstate as i32,
                ..Default::default()
            },
        )
        .await;
        assert!(early_pushes.is_empty());
        let baseline = state.sync_state.expect("negotiated v2 baseline");
        assert_eq!(
            baseline.pts, login,
            "the old welcome is already below the baseline"
        );
        let difference = |id, from: SyncState| ApiRequest {
            request_id: id,
            app_id,
            method_id: ApiMethodId::ApiUpdatesGetdifference as i32,
            params: UpdatesGetDifferenceRequest {
                from_state: Some(from),
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        };
        let (empty, before_job): (UpdatesGetDifferenceResponse, _) =
            rpc(&mut socket, &channel, difference(2, baseline.clone())).await;
        assert!(before_job.is_empty());
        assert!(matches!(
            empty.result.unwrap().kind,
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_))
        ));
        if let Some(id) = historical {
            check_historical_welcome(&mut socket, &channel, app_id, id).await;
        }

        assert_eq!(runner.tick(&worker).await.unwrap(), 1);
        if login == 1 {
            assert_eq!(runner.tick(&worker).await.unwrap(), 1);
        }
        assert_eq!(runner.tick(&worker).await.unwrap(), 0);
        assert!(consumer.consume_once_async(32).await > 0);
        let (delta, live): (UpdatesGetDifferenceResponse, _) =
            rpc(&mut socket, &channel, difference(7, baseline.clone())).await;
        assert_eq!(delta.sync_state.unwrap().pts, baseline.pts + 1);
        let Some(updates_difference::Kind::UpdatesDifference(page)) = delta.result.unwrap().kind
        else {
            panic!("expected one complete difference page");
        };
        assert!(page.other_updates.is_empty());
        assert_eq!(page.new_messages.len(), 1);
        assert_eq!(live.len(), 1);
        let packet = uk::decode_push(&live[0]).unwrap();
        let Some(uk_updates::Kind::Updates(packet)) = packet.kind else {
            panic!("expected an account updates packet");
        };
        assert_eq!(packet.updates.len(), 1);
        let Some(uk_update::Kind::UpdateNewMessage(update)) = &packet.updates[0].kind else {
            panic!("expected the PLAIN welcome update");
        };
        assert_eq!(i64::from(update.pts), baseline.pts + 1);
        assert_eq!(update.pts_count, 1);
        assert_eq!(update.message.as_ref(), page.new_messages.first());
        assert!(
            matches!(&page.new_messages[0].kind, Some(uk_message::Kind::MessageZymix(message))
            if message.payload == "welcome after first sync")
        );
        assert_eq!(fixture.pts_rows(RECIPIENT), login + 1);
        assert_eq!(fixture.messages(), login + 1);
        authorized.push(scope.auth_session_id);
        socket.send(WsMessage::Close(None)).await.unwrap();
    }
    let calls = hook.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0], calls[1],
        "retry returns the original message and random ID"
    );
    assert_eq!([calls[0].0, calls[2].0], authorized.as_slice());
    assert_ne!(calls[0].1, calls[2].1);
    assert_ne!(calls[0].2, calls[2].2);
    lease::release(
        &mut fixture.pool.get().unwrap(),
        runner.name(),
        holder,
        fencing,
    )
    .unwrap();
}
