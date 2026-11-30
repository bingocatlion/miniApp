//! Production envelope RPCs on two Wire2 listeners backed by one migrated PostgreSQL database.

use super::{envelope_test_pool, first_sync_fixture, wire2_socket};
use actix_web::{dev::ServerHandle, web, App, HttpServer};
use awc::ws::{Frame, Message as WsMessage};
use diesel::connection::SimpleConnection;
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};
use futures_util::{Sink, SinkExt, Stream};
use im_protocol::protocol::{
    api_response, message_content, message_envelope, uk_update, uk_updates, updates_difference,
    ApiMethodId, ApiRequest, ApiResponse, ConversationKind, ConversationRef, MessageContent,
    MessageEnvelope, MessagesAckInboxRequest, MessagesAckInboxResponse, MessagesGetInboxRequest,
    MessagesGetInboxResponse, MessagesSendRequest, MessagesSendResponse, TextContent,
    UpdateMessageCtor, UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
    UpdatesGetStateResponse,
};
use im_protocol::server::session_auth::{AuthFuture, AuthenticatedIdentity, SessionAuthenticator};
use im_protocol::server::{InMemoryServerStorage, MessageServer, ServerConfig, ServerKeyManager};
use im_protocol::wire2::auth::credentials_rejected;
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::{session_state, ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2};
use im_protocol::wire2::{
    device_id_for_static_key, keys::x25519_public, uk, ClientHandshakeConfig, Fields,
    PinnedServerKey, ServerKeySet, SessionHandle, TransportKind, WireMessage,
};
#[cfg(feature = "redis-cache")]
#[path = "../support/fixture_proxy.rs"]
mod fixture_proxy;

#[cfg(feature = "redis-cache")]
use mp_im::cluster::{ClusterNodeInfo, RedisClusterRegistry, SharedClusterRegistry};
use mp_im::envelope::rpc::PgPool;
#[cfg(feature = "redis-cache")]
use mp_im::protocol::websocket::gateway::RedisEnvelopeRelay;
use mp_im::protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway};
use mp_im::protocol::{PostgresResumeStore, Wire2EnvelopeHost, Wire2Gateway};
use mp_im::updates::types::{UpdateMessage, UpdatesStorageError};
#[cfg(feature = "redis-cache")]
use mp_infra::cache::{CacheClient, CacheKeyspace};
use prost::Message;
use std::{net::TcpListener, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use uuid::Uuid;

const APP_ID: i64 = 7;
const APP_REF: &str = "independent-envelope";
const SENDER_KEY: [u8; 32] = [0x3d; 32];
const RECIPIENT_KEY: [u8; 32] = [0x3e; 32];

struct Authority {
    sender: AuthenticatedIdentity,
    recipient: AuthenticatedIdentity,
}

impl SessionAuthenticator for Authority {
    /// Supplies fixture principals already bound to their Noise devices.
    fn verify_access_token<'a>(&'a self, token: &'a str) -> AuthFuture<'a, AuthenticatedIdentity> {
        Box::pin(async move {
            match token {
                "sender" => Ok(self.sender.clone()),
                "recipient" => Ok(self.recipient.clone()),
                _ => Err(credentials_rejected()),
            }
        })
    }
}

type Gateway = Wire2WebSocketGateway<InMemoryServerStorage>;

#[derive(Clone)]
enum DeliveryFixture {
    InProcess(mpsc::Sender<UpdateMessage>),
    #[cfg(feature = "redis-cache")]
    Redis(CacheClient),
}

struct Listener {
    gateway: Arc<Gateway>,
    url: String,
    key: PinnedServerKey,
    handle: ServerHandle,
    #[cfg(feature = "redis-cache")]
    relay: Option<RedisEnvelopeRelay>,
}

impl Listener {
    /// Starts a real TCP listener with the shared PostgreSQL runtime and app allowlist.
    fn start(
        seed: u8,
        pool: PgPool,
        authority: Arc<Authority>,
        tenant: Uuid,
        delivery: DeliveryFixture,
    ) -> Self {
        let keys = ServerKeyManager::new(ServerKeySet::single_active([seed; 32], now_us() - 1));
        let key = keys.pinned_key().unwrap();
        let mut auth = Wire2Gateway::default();
        auth.install_envelope_policy(
            &[Wire2EnvelopeHost {
                app_ref: APP_REF.into(),
                app_id: APP_ID,
                tenant_id: tenant,
            }],
            &keys,
        )
        .unwrap();
        auth.set_shared_resume(Arc::new(PostgresResumeStore::new(pool.clone())));
        let gateway = Wire2WebSocketGateway::new(
            MessageServer::with_key_manager(
                Arc::new(InMemoryServerStorage::new()),
                ServerConfig::default(),
                keys,
            ),
            auth.session_auth(|_| authority),
            tokio::runtime::Handle::current(),
            Wire2WebSocketConfig::default(),
        );
        let check_quota = |app_id| {
            assert_eq!(app_id, APP_ID);
            Ok(())
        };
        #[cfg(feature = "redis-cache")]
        let mut relay = None;
        let gateway = match delivery {
            DeliveryFixture::InProcess(publish) => Arc::new(gateway.with_postgres_envelope(
                pool,
                Default::default(),
                check_quota,
                move |message| {
                    publish
                        .try_send(message.clone())
                        .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))
                },
            )),
            #[cfg(feature = "redis-cache")]
            DeliveryFixture::Redis(cache) => {
                let (gateway, handle) = gateway.with_redis_envelope(
                    pool,
                    Default::default(),
                    check_quota,
                    cache,
                    u64::from(seed),
                );
                relay = Some(handle);
                gateway
            }
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws/integrated", listener.local_addr().unwrap());
        let app_gateway = gateway.clone();
        let server = HttpServer::new(move || {
            App::new()
                .app_data(web::Data::from(app_gateway.clone()))
                .configure(Gateway::configure)
        })
        .workers(1)
        .disable_signals()
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        actix_web::rt::spawn(server);
        Self {
            gateway,
            url,
            key,
            handle,
            #[cfg(feature = "redis-cache")]
            relay,
        }
    }

    /// Uses this node's static key and the client's unchanged Noise device key.
    fn handshake(&self, client_static_private: [u8; 32]) -> ClientHandshakeConfig {
        ClientHandshakeConfig {
            server_key: self.key.clone(),
            app_ref: APP_REF.into(),
            client_build: "envelope-standalone-test".into(),
            transport: TransportKind::Wss,
            client_static_private,
            offer: ClientOffer {
                capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
                ..Default::default()
            },
            rekey: Default::default(),
        }
    }

    /// Stops the worker and waits for the shared resume snapshot to commit.
    async fn stop(self) {
        self.handle.stop(false).await;
        assert!(self.gateway.drain(Duration::from_secs(3)).await);
    }
}

/// Produces a principal whose device ID matches the independently negotiated Noise key.
fn identity(tenant: Uuid, user_id: i64, key: [u8; 32]) -> AuthenticatedIdentity {
    AuthenticatedIdentity {
        user_id,
        device_id: device_id_for_static_key(&x25519_public(&key)),
        session_id: user_id + 40,
        app_id: APP_ID,
        auth_session_id: Uuid::now_v7().to_string(),
        tenant_id: tenant.to_string(),
        account_ref: format!("acct_{user_id}"),
        session_expires_at_us: now_us() + 900_000_000,
        platform_binding: None,
    }
}

/// Reads the next non-control message and enqueues any Wire2 frames it produced.
async fn receive<S, E>(socket: &mut S, session: &SessionHandle) -> WireMessage
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let opened = session
                .open(&wire2_socket::read_binary(socket).await)
                .unwrap();
            for followup in opened.outbound {
                socket
                    .send(WsMessage::Binary(followup.into()))
                    .await
                    .unwrap();
            }
            if let Some(message) = opened.messages.into_iter().next() {
                return message;
            }
        }
    })
    .await
    .expect("Wire2 application message in time")
}

/// Sends one encrypted request and awaits its matching response, while skipping interleaved pushes.
async fn request<S, E>(
    socket: &mut S,
    session: &SessionHandle,
    id: u64,
    method: ApiMethodId,
    params: Vec<u8>,
) -> ApiResponse
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    request_with_pushes(socket, session, id, method, params)
        .await
        .0
}

/// Sends one encrypted request and awaits its matching response, allowing queued PUSHes.
async fn request_with_pushes<S, E>(
    socket: &mut S,
    session: &SessionHandle,
    id: u64,
    method: ApiMethodId,
    params: Vec<u8>,
) -> (ApiResponse, Vec<WireMessage>)
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let message = uk::request_message(
        id,
        &ApiRequest {
            request_id: id as i64,
            method_id: method as i32,
            app_id: APP_ID,
            params,
            ..Default::default()
        },
        5_000,
    );
    for frame in session.seal(&message).unwrap() {
        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
    }
    let mut pushes = Vec::new();
    loop {
        let reply = receive(socket, session).await;
        match reply.fields {
            Fields::Response { request_id, .. } if request_id == id => {
                return (uk::decode_response(&reply).unwrap(), pushes);
            }
            Fields::Push { .. } => pushes.push(reply),
            _ => panic!("unexpected Wire2 reply: {:?}", reply.fields),
        }
    }
}

/// Extracts a successful protobuf reply with a readable failure at the call site.
fn decode<T: Message + Default>(reply: ApiResponse) -> T {
    let Some(api_response::Result::Data(bytes)) = reply.result else {
        panic!("expected successful RPC: {reply:?}");
    };
    T::decode(bytes.as_slice()).unwrap()
}

/// Encodes the canonical private-message batch from user 10 to user 20.
fn batch(ids: &[i64]) -> Vec<u8> {
    MessagesSendRequest {
        envelopes: ids
            .iter()
            .map(|&random_id| MessageEnvelope {
                version: 1,
                conversation: Some(ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: 10,
                    user_hi: 20,
                    ..Default::default()
                }),
                random_id,
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text: format!("message-{random_id}"),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            })
            .collect(),
        e2ee: None,
    }
    .encode_to_vec()
}

/// Reads the canonical message position and text from a realtime or difference update.
fn message_position(update: &im_protocol::protocol::UkUpdate) -> (i64, String) {
    let Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
        pts,
        message: Some(message),
        ..
    })) = &update.kind
    else {
        panic!("expected a canonical update: {update:?}");
    };
    let Some(message_envelope::Payload::Plain(content)) = message
        .envelope
        .as_ref()
        .and_then(|envelope| envelope.payload.as_ref())
    else {
        panic!("expected a plain envelope");
    };
    let Some(message_content::Kind::Text(text)) = &content.kind else {
        panic!("expected a plain text message");
    };
    (*pts, text.text.clone())
}

/// Extracts the single canonical account update carried in a Wire2 push.
fn push_position(event: WireMessage) -> (i64, String) {
    assert!(matches!(event.fields, Fields::Push { .. }));
    let packet = uk::decode_push(&event).unwrap();
    let Some(uk_updates::Kind::Updates(updates)) = packet.kind else {
        panic!("expected batched push");
    };
    assert_eq!(updates.updates.len(), 1);
    message_position(&updates.updates[0])
}

/// Runs v2 baseline, inbox, online delivery and cross-listener recovery over real TCP.
#[actix_web::test]
async fn standalone_wire2_delivers_and_recovers_committed_envelopes() {
    exercise_delivery(false).await;
}

/// Runs the shared delivery contract over real Redis and across a temporary network partition.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn standalone_wire2_redis_delivers_and_recovers_committed_envelopes() {
    exercise_delivery(true).await;
}

/// Waits for both nodes to enter the expected subscription state.
#[cfg(feature = "redis-cache")]
async fn wait_for_subscriptions(left: &Listener, right: &Listener, subscribed: bool) {
    tokio::time::timeout(Duration::from_secs(6), async {
        while [left, right]
            .iter()
            .any(|node| node.relay.as_ref().unwrap().is_subscribed() != subscribed)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Redis subscription state changed");
}

/// Maintains quiet Wire2 authorizations and resume state at the hourly scan deadline.
#[actix_web::test]
async fn should_refresh_idle_standalone_envelope_connection_on_the_hour() {
    use diesel::sql_types::{BigInt, Bool, Uuid as SqlUuid};

    #[derive(QueryableByName)]
    struct Activity {
        #[diesel(sql_type = Bool)]
        refreshed: bool,
    }

    // given
    let device = device_id_for_static_key(&x25519_public(&SENDER_KEY));
    let (url, tenant, _) = first_sync_fixture("standalone_online_activity", device);
    let mut db = PgConnection::establish(&url).unwrap();
    let sender = identity(tenant, 10, SENDER_KEY);
    let authorization = Uuid::parse_str(&sender.auth_session_id).unwrap();
    let disconnected = Uuid::new_v4();
    let authority = Arc::new(Authority {
        sender,
        recipient: identity(tenant, 20, RECIPIENT_KEY),
    });
    let (publish, _events) = mpsc::channel(4);
    let listener = Listener::start(
        0x54,
        envelope_test_pool(&url),
        authority,
        tenant,
        DeliveryFixture::InProcess(publish),
    );
    let client = awc::Client::new();
    let (_, mut socket) = client.ws(listener.url.as_str()).connect().await.unwrap();
    let (status, _, wire) = wire2_socket::open_wire_with_state(
        &mut socket,
        listener.handshake(SENDER_KEY),
        ClientAuth {
            access_token: "sender".into(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::AUTHENTICATED);
    let _: UpdatesGetStateResponse = decode(
        request(
            &mut socket,
            &wire,
            1,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await,
    );

    // Replace the current timestamps with old fixture rows after the connection finishes its baseline.
    db.batch_execute(&format!(
        "DELETE FROM ab_im.im_sync_sessions WHERE tenant_id='{tenant}' AND app_id={APP_ID}
           AND user_id=10 AND device_id={device} AND auth_session_id='{authorization}';
         INSERT INTO ab_im.im_sync_sessions
             (tenant_id, app_id, user_id, device_id, auth_session_id, created_at, first_state_at, last_seen_at)
         VALUES ('{tenant}',{APP_ID},10,{device},'{authorization}',now()-interval '3 days',now()-interval '2 days',now()-interval '2 days'),
                ('{tenant}',{APP_ID},10,{device},'{disconnected}',now()-interval '3 days',now()-interval '2 days',now()-interval '2 days');
         INSERT INTO ab_im.wire2_resume_sessions (token_hash, app_ref, static_key_hash, tenant_id,
             app_id, user_id, device_id, protocol_session_id, auth_session_id, account_ref,
             session_expires_at_us, gate, push_state, expires_at)
         SELECT decode(lpad(to_hex(i),64,'0'),'hex'),'{APP_REF}',decode(repeat('ab',32),'hex'),
             '{tenant}',{APP_ID},10,{device},50,'{disconnected}','acct_10',1,2,decode('','hex'),
             now() + CASE WHEN i <= 501 THEN interval '-1 hour' ELSE interval '1 hour' END
         FROM generate_series(1,502) i;"
    )).unwrap();
    let refreshed = |db: &mut PgConnection, auth| {
        diesel::sql_query("SELECT last_seen_at > now() - interval '1 day' AS refreshed
            FROM ab_im.im_sync_sessions
            WHERE tenant_id=$1 AND app_id=$2 AND user_id=10 AND device_id=$3 AND auth_session_id=$4")
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(APP_ID)
            .bind::<BigInt, _>(device)
            .bind::<SqlUuid, _>(auth)
            .get_result::<Activity>(db).unwrap().refreshed
    };
    let pruned = |db: &mut PgConnection| {
        diesel::sql_query(
            "SELECT count(*) = 1 AND min(expires_at) > now() AS refreshed
            FROM ab_im.wire2_resume_sessions WHERE auth_session_id=$1",
        )
        .bind::<SqlUuid, _>(disconnected)
        .get_result::<Activity>(db)
        .unwrap()
        .refreshed
    };
    tokio::time::pause();
    let maintenance = listener
        .gateway
        .start_online_envelope_activity()
        .await
        .unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(3599)).await;
    assert!(!refreshed(&mut db, authorization));

    // when
    tokio::time::advance(Duration::from_millis(1002)).await;

    // then
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !refreshed(&mut db, authorization) || !pruned(&mut db) {
        assert!(
            std::time::Instant::now() < deadline,
            "the hourly scan refreshes the live authorization and prunes expired resume rows"
        );
        tokio::task::yield_now().await;
    }
    assert!(!refreshed(&mut db, disconnected));
    maintenance.shutdown().await;
    tokio::time::resume();
    listener.stop().await;
}

/// Runs the same plaintext send and sync contract through both delivery configurations.
async fn exercise_delivery(use_redis: bool) {
    let device = device_id_for_static_key(&x25519_public(&SENDER_KEY));
    let (url, tenant, _) = first_sync_fixture("standalone_envelope", device);
    let mut setup = PgConnection::establish(&url).unwrap();
    setup
        .batch_execute(&format!(
            "WITH recipient AS (
           INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,host_app_id,host_user_id)
           SELECT tenant_id,'standalone_recipient','host',ab_app_id,'receiver'
           FROM ab_im.tenant_app_id_mappings WHERE tenant_id='{tenant}' AND app_id=7
           RETURNING id,tenant_id
         )
         INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
         SELECT id,tenant_id,20 FROM recipient;"
        ))
        .unwrap();
    let pool = envelope_test_pool(&url);
    let authority = Arc::new(Authority {
        sender: identity(tenant, 10, SENDER_KEY),
        recipient: identity(tenant, 20, RECIPIENT_KEY),
    });
    let (publish, mut events) = mpsc::channel(16);
    let delivery = DeliveryFixture::InProcess(publish);
    #[cfg(feature = "redis-cache")]
    let (delivery, redis) = if use_redis {
        let url = std::env::var("MP_TEST_REDIS_URL")
            .or_else(|_| std::env::var("REDIS_URL"))
            .expect("Redis fixture for standalone gateway");
        let mut url = url::Url::parse(&url).expect("valid Redis fixture URI");
        let keys = CacheKeyspace::new("test", Some(&format!("mp:standalone:{tenant}:"))).unwrap();
        let registry_key = keys.key("mp:im:cluster").unwrap();
        let registry: SharedClusterRegistry = Arc::new(
            RedisClusterRegistry::new(url.as_str(), registry_key.as_str(), 0x52, "left".into(), 2)
                .unwrap(),
        );
        registry.register_node(ClusterNodeInfo::new(0x53, "right".into()));
        let upstream =
            tokio::net::lookup_host((url.host_str().unwrap(), url.port().unwrap_or(6379)))
                .await
                .unwrap()
                .next()
                .unwrap();
        let proxy = fixture_proxy::FixtureProxy::start(upstream).await;
        url.set_host(Some("127.0.0.1")).unwrap();
        url.set_port(Some(proxy.address.port())).unwrap();
        let cache = CacheClient::open(url.as_str(), keys).unwrap();
        (
            DeliveryFixture::Redis(cache),
            Some((proxy, upstream, registry)),
        )
    } else {
        (delivery, None)
    };
    let left = Listener::start(
        0x52,
        pool.clone(),
        authority.clone(),
        tenant,
        delivery.clone(),
    );
    let right = Listener::start(0x53, pool, authority, tenant, delivery);
    #[cfg(feature = "redis-cache")]
    if use_redis {
        wait_for_subscriptions(&left, &right, true).await;
    }
    let client = awc::Client::new();
    let (_, mut sender) = client.ws(left.url.as_str()).connect().await.unwrap();
    let (status, _, sender_session) = wire2_socket::open_wire_with_state(
        &mut sender,
        left.handshake(SENDER_KEY),
        ClientAuth {
            access_token: "sender".into(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::AUTHENTICATED);
    let (_, mut recipient) = client.ws(right.url.as_str()).connect().await.unwrap();
    let (status, connected, recipient_session) = wire2_socket::open_wire_with_state(
        &mut recipient,
        right.handshake(RECIPIENT_KEY),
        ClientAuth {
            access_token: "recipient".into(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::AUTHENTICATED);
    assert!(!connected.resume_token.is_empty());

    let denied = request(
        &mut sender,
        &sender_session,
        1,
        ApiMethodId::ApiMessagesSend,
        batch(&[999]),
    )
    .await;
    assert!(matches!(denied.result, Some(api_response::Result::Error(error)) if error.code == 428));
    let sender_state = decode::<UpdatesGetStateResponse>(
        request(
            &mut sender,
            &sender_session,
            2,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await,
    )
    .sync_state
    .unwrap();
    assert_eq!(sender_state.pts, (1 << 32) + 33);
    let inbox = decode::<MessagesGetInboxResponse>(
        request(
            &mut sender,
            &sender_session,
            3,
            ApiMethodId::ApiMessagesGetInbox,
            MessagesGetInboxRequest {
                after_qts: sender_state.qts,
                limit: 10,
            }
            .encode_to_vec(),
        )
        .await,
    );
    assert_eq!(inbox.entries.len(), 2);
    let ack = decode::<MessagesAckInboxResponse>(
        request(
            &mut sender,
            &sender_session,
            4,
            ApiMethodId::ApiMessagesAckInbox,
            MessagesAckInboxRequest {
                max_qts: inbox.covered_qts,
            }
            .encode_to_vec(),
        )
        .await,
    );
    assert_eq!(ack.acked, 2);
    let mut recipient_state = decode::<UpdatesGetStateResponse>(
        request(
            &mut recipient,
            &recipient_session,
            1,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await,
    )
    .sync_state
    .unwrap();
    assert_eq!(recipient_state.pts, 3);
    #[cfg(feature = "redis-cache")]
    let recipient_device = device_id_for_static_key(&x25519_public(&RECIPIENT_KEY));
    #[cfg(feature = "redis-cache")]
    if let Some((_, _, registry)) = &redis {
        let presence = left.relay.as_ref().unwrap().device_presence();
        let devices = presence.online_devices(registry, APP_ID, 20).await.unwrap();
        assert_eq!(devices, [recipient_device].into());
    }

    let first = decode::<MessagesSendResponse>(
        request(
            &mut sender,
            &sender_session,
            5,
            ApiMethodId::ApiMessagesSend,
            batch(&[101]),
        )
        .await,
    );
    assert_eq!(first.results[0].pts, sender_state.pts + 1);
    if !use_redis {
        for _ in 0..2 {
            let message = tokio::time::timeout(Duration::from_secs(4), events.recv())
                .await
                .unwrap()
                .unwrap();
            match message.user_id {
                10 => assert_eq!(
                    left.gateway.deliver_committed_pts(message).await.unwrap(),
                    1
                ),
                20 => assert_eq!(
                    right.gateway.deliver_committed_pts(message).await.unwrap(),
                    1
                ),
                owner => panic!("unexpected PTS owner {owner}"),
            }
        }
    }
    let live = receive(&mut recipient, &recipient_session).await;
    recipient_state.pts += 1;
    assert_eq!(
        push_position(live),
        (recipient_state.pts, "message-101".into())
    );

    // Keep the restored proxy alive until both socket phases finish.
    #[cfg(feature = "redis-cache")]
    let _restored_proxy = if let Some((proxy, upstream, registry)) = redis {
        let address = proxy.address;
        proxy.stop().await;
        wait_for_subscriptions(&left, &right, false).await;
        let presence = left.relay.as_ref().unwrap().device_presence();
        assert_eq!(
            presence.online_devices(&registry, APP_ID, 20).await,
            Err("peer presence timeout"),
            "live devices cannot be classified when a registered peer cannot reply"
        );
        let (partitioned, pushes) = request_with_pushes(
            &mut sender,
            &sender_session,
            6,
            ApiMethodId::ApiMessagesSend,
            batch(&[102]),
        )
        .await;
        let partitioned = decode::<MessagesSendResponse>(partitioned);
        assert_eq!(partitioned.results[0].pts, sender_state.pts + 2);
        // The same-node sender still receives this PTS and the remote connection has no push.
        let expected = (sender_state.pts + 2, "message-102".into());
        if !pushes
            .into_iter()
            .map(push_position)
            .any(|position| position == expected)
        {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let event = receive(&mut sender, &sender_session).await;
                    if push_position(event) == expected {
                        break;
                    }
                }
            })
            .await
            .expect("same-node push during Redis outage");
        }
        assert!(
            tokio::time::timeout(
                Duration::from_millis(200),
                receive(&mut recipient, &recipient_session),
            )
            .await
            .is_err(),
            "peer must not receive the partitioned update"
        );

        let proxy = fixture_proxy::FixtureProxy::start_at(address, upstream).await;
        wait_for_subscriptions(&left, &right, true).await;
        let devices = presence
            .online_devices(&registry, APP_ID, 20)
            .await
            .unwrap();
        assert_eq!(devices, [recipient_device].into());
        let recovered = decode::<MessagesSendResponse>(
            request(
                &mut sender,
                &sender_session,
                7,
                ApiMethodId::ApiMessagesSend,
                batch(&[103]),
            )
            .await,
        );
        assert_eq!(recovered.results[0].pts, sender_state.pts + 3);
        let after_rejoin = receive(&mut recipient, &recipient_session).await;
        assert_eq!(
            push_position(after_rejoin),
            (recipient_state.pts + 2, "message-103".into())
        );
        Some(proxy)
    } else {
        None
    };

    right.stop().await;
    drop(recipient);
    let offline_ids: &[i64] = if use_redis { &[104, 105] } else { &[102, 103] };
    let offline = decode::<MessagesSendResponse>(
        request(
            &mut sender,
            &sender_session,
            8,
            ApiMethodId::ApiMessagesSend,
            batch(offline_ids),
        )
        .await,
    );
    assert_eq!(offline.results.len(), 2);
    let (_, mut resumed) = client.ws(left.url.as_str()).connect().await.unwrap();
    let (status, _, resumed_session) = wire2_socket::open_wire_with_state(
        &mut resumed,
        left.handshake(RECIPIENT_KEY),
        ClientAuth {
            resume_token: connected.resume_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::RESUMED);
    let from_pts = recipient_state.pts;
    let delta = decode::<UpdatesGetDifferenceResponse>(
        request(
            &mut resumed,
            &resumed_session,
            1,
            ApiMethodId::ApiUpdatesGetdifference,
            UpdatesGetDifferenceRequest {
                from_state: Some(recipient_state),
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .await,
    );
    let missing = if use_redis { 4 } else { 2 };
    assert_eq!(delta.sync_state.unwrap().pts, from_pts + missing);
    let Some(updates_difference::Kind::UpdatesDifference(page)) = delta.result.unwrap().kind else {
        panic!("expected completed difference page");
    };
    let expected: Vec<_> = (1..=missing)
        .map(|offset| (from_pts + offset, format!("message-{}", 101 + offset)))
        .collect();
    assert_eq!(
        page.other_updates
            .iter()
            .map(message_position)
            .collect::<Vec<_>>(),
        expected
    );

    #[derive(QueryableByName)]
    struct ReadyCount {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }
    let jobs: ReadyCount = diesel::sql_query(
        "SELECT count(*) AS count FROM mp_platform.async_job
         WHERE tenant_id = $1 AND kind = 'im.device_ready' AND params->>'response_enqueued' = 'true'",
    ).bind::<diesel::sql_types::Uuid, _>(tenant).get_result(&mut setup).unwrap();
    assert_eq!(jobs.count, 2);
    left.stop().await;
    if use_redis {
        println!("STANDALONE_REDIS_ENVELOPE_WIRE2_PASS");
    } else {
        println!("STANDALONE_ENVELOPE_WIRE2_PASS");
    }
}
