//! Platform OAuth and Wire2 acceptance for two online host accounts.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;
#[allow(dead_code)]
#[path = "support/wire2_socket.rs"]
mod wire2_socket;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use actix_web::{http::header, test, web, App};
use awc::ws::{Frame, Message as WsMessage};
use chrono::Utc;
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::{Connection, PgConnection, RunQueryDsl};
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use im_protocol::protocol::{
    api_response, message_content, message_envelope, uk_update, uk_updates, ApiMethodId,
    ApiRequest, ConversationKind, ConversationRef, MessageContent, MessageEnvelope,
    MessagesSendRequest, MessagesSendResponse, P2pCallDeviceTarget, P2pCallGetStateRequest,
    P2pCallGetStateResponse, P2pCallHangupRequest, P2pCallRejectRequest, P2pCallRequestRequest,
    P2pCallRequestResponse, P2pDevicePeer, P2pEndpointInfo, P2pMailboxGetStateRequest,
    P2pMailboxGetStateResponse, P2pMailboxItem, P2pMailboxPullRequest, P2pMailboxPullResponse,
    P2pMailboxPutBatchRequest, P2pPayloadTypeValue, P2pPeerListRequest, P2pPeerListResponse,
    P2pPeerRegisterRequest, P2pRouteValue, TextContent,
};
use im_protocol::wire2::{
    control::{error_code, session_state, ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2},
    keys::x25519_public,
    prologue::TransportKind,
    uk, ClientHandshakeConfig, Fields, SessionHandle, WireMessage,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind};
use mp_sdk_core::group_channel_session::SessionRpcTransport;
use mp_sdk_core::p2p::{
    MemoryP2pStorage, P2pCallState, P2pMailboxSyncConfig, P2pMailboxSyncService,
};
use mp_server::config::AppConfig;
use mp_server::messaging::{
    connection_manager::ConnectionManager as OnlineConnectionManager,
    protocol_server::{ProtocolServer, ProtocolServerConfig},
    protocol_storage::SharedServerStorage,
    push_bridge::ConnectionManagerPushBridge,
    wire2_auth::{PlatformSessionAuthenticator, Wire2EnvelopeHost},
};
use mp_server::repository::{
    diesel_impl::{
        device_binding::DeviceBindingRepository,
        device_certificate_keys::DeviceCertificateKeyRepository,
        device_key::DeviceScope,
        host_session::{HostSessionRepository, HostSessionRequest},
    },
    DatabaseManager,
};
use mp_server::roles::Surface;
use mp_server::security::kms::{DeviceCertificateSigningKey, LocalKmsEnvelope};
use mp_server::services::{
    device_certificate::DeviceCertificateService,
    im_credentials::{ImCredentialService, ImCredentialSettings},
    tenant_key::TenantKeyService,
};
use mp_server::surfaces::{self, device_session::DeviceSessionVerifier, SurfaceChains};
use mp_server::worker::SystemClock;
use prost::Message as _;
use serde_json::Value;
use uuid::Uuid;

const HOST_REF: &str = "hosts_online_delivery";
const APP_ID: i64 = 741;
const TEXT: &str = "hello from an online platform user";
const CONSENT_ISSUER: &str = "r1-online.fixture.invalid";
static UPDATES_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Delivery,
    #[cfg(feature = "redis-cache")]
    CrossGatewayDelivery,
    CallSignaling,
    PeerCertificateRevocation,
    PeerRevocationCommitOrder,
    #[cfg(feature = "redis-cache")]
    CrossGatewayCall,
    RevocationSweep,
    #[cfg(feature = "redis-cache")]
    RevocationNotification,
    #[cfg(feature = "miniapp-sdk-oauth")]
    ConsentRevocation {
        notify: bool,
    },
}

impl Scenario {
    /// Selects a committed direct message, with or without a peer gateway.
    fn sends_dm(self) -> bool {
        match self {
            Self::Delivery => true,
            #[cfg(feature = "redis-cache")]
            Self::CrossGatewayDelivery => true,
            _ => false,
        }
    }

    /// Runs both gateway lifecycles and routes the second user to the peer.
    #[cfg(feature = "redis-cache")]
    fn uses_peer_gateway(self) -> bool {
        matches!(self, Self::CrossGatewayDelivery | Self::CrossGatewayCall)
    }

    /// Selects the call contract with either one or two gateways.
    fn call_signaling(self) -> bool {
        match self {
            Self::CallSignaling => true,
            #[cfg(feature = "redis-cache")]
            Self::CrossGatewayCall => true,
            _ => false,
        }
    }

    /// The call and revocation contracts both start with registered, signed peers.
    fn requires_peers(self) -> bool {
        self.call_signaling()
            || matches!(
                self,
                Self::PeerCertificateRevocation | Self::PeerRevocationCommitOrder
            )
    }

    /// Selects the Bearer-bound IM authority and the R1 user route.
    fn revokes_consent(self) -> bool {
        match self {
            #[cfg(feature = "miniapp-sdk-oauth")]
            Self::ConsentRevocation { .. } => true,
            _ => false,
        }
    }

    /// Installs the production notification bridge only for the fast path.
    fn notifies_revocation(self) -> bool {
        match self {
            #[cfg(feature = "redis-cache")]
            Self::RevocationNotification => true,
            #[cfg(feature = "miniapp-sdk-oauth")]
            Self::ConsentRevocation { notify: true } => true,
            _ => false,
        }
    }
}

/// Closes the connection while the socket actor's runtime is still available.
async fn close_socket<S, E>(socket: &mut S)
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    E: std::fmt::Debug,
{
    if socket.send(WsMessage::Close(None)).await.is_ok() {
        tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(Ok(frame)) = socket.next().await {
                if matches!(frame, Frame::Close(_)) {
                    break;
                }
            }
        })
        .await
        .expect("gateway closes the connection");
    }
}

/// Attaches a real OAuth worker after taking its PostgreSQL lease and opening LISTEN.
#[cfg(feature = "redis-cache")]
async fn attach_revocation_worker(
    url: &str,
    pool: &mp_server::db::DbPool,
    cache: mp_infra::cache::CacheClient,
) -> (
    mp_server::oauth_revocation::OAuthRevocationWorker,
    mp_server::worker::WorkerCtx,
) {
    use mp_server::{
        oauth_revocation::OAuthRevocationWorker,
        worker::{lease, Worker, WorkerCtx},
    };

    let worker =
        OAuthRevocationWorker::new(Arc::new(SystemClock)).with_notifications(url.to_owned(), cache);
    let holder = "online-im-bridge";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        worker.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let context = WorkerCtx {
        pool: pool.clone(),
        name: worker.name(),
        domain: worker.domain(),
        holder: holder.into(),
        fencing,
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
    (worker, context)
}

/// Binds a distinct registered device to a host user through the production repositories.
fn bind_user(
    seed: &mut PgConnection,
    auth: &mut PgConnection,
    scope: DeviceScope,
    host_user_id: &str,
    signer: &SigningKey,
) -> OpaqueToken {
    let device = Uuid::now_v7();
    let DeviceScope {
        tenant_id,
        host_app_id,
    } = scope;
    let public_key = signer.verifying_key().to_bytes();
    let public_hex = hex::encode(public_key);
    let hash = hex::encode(device.as_bytes().repeat(2));
    seed.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key)
         VALUES ('{device}', '{tenant_id}', '{host_app_id}', decode('{hash}', 'hex'),
                 decode('{public_hex}', 'hex'));"
    ))
    .unwrap();
    let now = Utc::now();
    let host_session = HostSessionRepository::issue(
        auth,
        scope,
        HostSessionRequest {
            host_user_id,
            profile: None,
            ttl_secs: None,
        },
        now,
    )
    .unwrap();
    DeviceBindingRepository::issue(
        auth,
        scope,
        device,
        &public_key,
        Some(&host_session.token.hash()),
        "production",
        now,
    )
    .unwrap()
    .token
}

/// Registers a shared MiniApp and auth issuer for the two application-scoped grants.
fn seed_consent_application(seed: &mut PgConnection, tenant: Uuid, host: Uuid) -> (Uuid, String) {
    let app = Uuid::now_v7();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let org = Uuid::now_v7();
    seed.batch_execute(&format!(
        "INSERT INTO public.users (id,tenant_id,username,email,password_hash)
           VALUES (541,'{tenant}','fixture-r1','fixture-r1@example.invalid','fixture');
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state)
           VALUES ('{org}','{tenant}','fixture-r1-org','R1 Fixture',541,'active');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state,approved_scopes)
           VALUES ('{app}','{tenant}','{org}','{app_ref}','R1 Fixture','active',ARRAY['im.session']);
         INSERT INTO mp_release.miniapp_host_binding (tenant_id,miniapp_id,host_app_id,state)
           VALUES ('{tenant}','{app}','{host}','approved');
         INSERT INTO mp_saas.tenant_domain (tenant_id,domain,kind,state,verify_token)
           VALUES ('{tenant}','{CONSENT_ISSUER}','auth_issuer','active','r1-fixture');
         INSERT INTO mp_auth.scope_catalog (scope,title_i18n,description_i18n,consent_required,tenant_disableable)
           VALUES ('openid','{{}}','{{}}',false,false),('im.session','{{}}','{{}}',true,true)
           ON CONFLICT (scope) DO NOTHING"
    )).unwrap();
    (app, format!("{app_ref}.sdk"))
}

/// Sends a protocol RPC over the authenticated socket and reads the matching response.
async fn call<S, E>(
    socket: &mut S,
    session: &SessionHandle,
    id: u64,
    method: ApiMethodId,
    params: Vec<u8>,
) -> Vec<u8>
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    call_result(socket, session, id, method, params)
        .await
        .unwrap_or_else(|code| panic!("{method:?} rejected with code {code}"))
}

/// Sends an authenticated request and preserves a rejection for negative cases.
async fn call_result<S, E>(
    socket: &mut S,
    session: &SessionHandle,
    id: u64,
    method: ApiMethodId,
    params: Vec<u8>,
) -> Result<Vec<u8>, i32>
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let request = uk::request_message(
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
    for frame in session.seal(&request).unwrap() {
        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
    }
    loop {
        let opened = session
            .open(&wire2_socket::read_binary(socket).await)
            .unwrap();
        for frame in opened.outbound {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        for message in opened.messages {
            match message.fields {
                Fields::Response { request_id, .. } if request_id == id => {
                    let response = uk::decode_response(&message).unwrap();
                    return match response.result {
                        Some(api_response::Result::Data(data)) if response.success => Ok(data),
                        Some(api_response::Result::Error(error)) => Err(error.code),
                        _ => panic!("{method:?}: {response:?}"),
                    };
                }
                Fields::Error { request_id, .. } if request_id == id => {
                    return Err(uk::decode_status(&message).unwrap().code as i32);
                }
                _ => {}
            }
        }
    }
}

/// Decodes PUSH updates using the same envelopes as the SDK.
fn push_updates(push: &WireMessage) -> Option<Vec<im_protocol::protocol::UkUpdate>> {
    let batch = uk::decode_push(push).ok()?;
    Some(match batch.kind? {
        uk_updates::Kind::Updates(batch) => batch.updates,
        uk_updates::Kind::UpdatesCombined(batch) => batch.updates,
        uk_updates::Kind::UpdateShort(batch) => batch.update.into_iter().collect(),
        _ => return None,
    })
}

/// Runs the SDK mailbox service against an authenticated Wire2 socket.
struct Wire2MailboxRpc {
    requests: tokio::sync::mpsc::Sender<MailboxRpcRequest>,
}

struct MailboxRpcRequest {
    method: ApiMethodId,
    payload: Vec<u8>,
    reply: tokio::sync::oneshot::Sender<Vec<u8>>,
}

#[async_trait::async_trait(?Send)]
impl SessionRpcTransport for Wire2MailboxRpc {
    /// This fixture uses the request/response path for every SDK mailbox method.
    async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        unreachable!("mailbox RPCs require a response")
    }

    /// Sends the SDK request to the test worker that owns the real socket.
    async fn call_with_response(
        &self,
        method_id: i32,
        payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        let (reply, receive) = tokio::sync::oneshot::channel();
        self.requests
            .send(MailboxRpcRequest {
                method: ApiMethodId::try_from(method_id).unwrap(),
                payload,
                reply,
            })
            .await
            .map_err(|_| {
                mp_sdk_core::errors::SdkError::InternalError("mailbox fixture stopped".into())
            })?;
        receive.await.map_err(|_| {
            mp_sdk_core::errors::SdkError::InternalError("mailbox response missing".into())
        })
    }
}

/// Extracts the stored plaintext envelope from an online PTS notification.
fn message_envelope(push: &WireMessage) -> Option<MessageEnvelope> {
    push_updates(push)?
        .into_iter()
        .find_map(|update| match update.kind? {
            uk_update::Kind::UpdateMessage(update) => update.message?.envelope,
            _ => None,
        })
}

/// Reads a typed business update from a real Noise session within a bounded deadline.
async fn read_update<S, E, T>(
    socket: &mut S,
    session: &SessionHandle,
    deadline: Duration,
    decode: impl Fn(uk_update::Kind) -> Option<T>,
) -> T
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    tokio::time::timeout(deadline, async {
        loop {
            let frame = match socket.next().await.expect("connected WebSocket").unwrap() {
                Frame::Binary(frame) => frame,
                Frame::Ping(_) | Frame::Pong(_) => continue,
                other => panic!("unexpected WebSocket frame {other:?}"),
            };
            let opened = session.open(&frame).unwrap();
            for frame in opened.outbound {
                socket.send(WsMessage::Binary(frame.into())).await.unwrap();
            }
            if let Some(item) = opened
                .messages
                .iter()
                .filter_map(push_updates)
                .flatten()
                .filter_map(|update| update.kind)
                .find_map(&decode)
            {
                return item;
            }
        }
    })
    .await
    .expect("online device receives the requested Wire2 update")
}

/// Starts both platform sessions through OAuth and receives a committed DM on a live Noise connection.
#[actix_web::test]
async fn should_deliver_text_when_both_users_online() {
    exercise_two_host_users(Scenario::Delivery).await;
}

/// A committed DM is delivered in real time when the users connect to different gateways.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_deliver_direct_messages_between_gateways() {
    exercise_two_host_users(Scenario::CrossGatewayDelivery).await;
}

/// Exchanges an offer and a rejection between two authenticated P2P call participants.
#[actix_web::test]
async fn should_relay_call_signaling_to_the_online_device() {
    exercise_two_host_users(Scenario::CallSignaling).await;
}

/// Removes the old proof after rotation while the device key row stays active.
#[actix_web::test]
async fn should_remove_peer_within_60s_when_cert_revoked() {
    exercise_two_host_users(Scenario::PeerCertificateRevocation).await;
}

/// Delivers an event whose transaction commits after a higher ID has already been sent.
#[actix_web::test]
async fn should_deliver_peer_revocations_committed_out_of_id_order() {
    exercise_two_host_users(Scenario::PeerRevocationCommitOrder).await;
}

/// Delivers call updates across two real Redis-connected Wire2 gateways.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_relay_call_signaling_between_gateways() {
    exercise_two_host_users(Scenario::CrossGatewayCall).await;
}

/// Revokes one bound host user while both platform connections remain online.
#[actix_web::test]
async fn should_close_connection_within_60s_when_host_session_revoked() {
    exercise_two_host_users(Scenario::RevocationSweep).await;
}

/// Runs the same live closure through the committed PostgreSQL receipt and Redis channel.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_close_revoked_connection_before_the_fallback_sweep() {
    exercise_two_host_users(Scenario::RevocationNotification).await;
}

/// A committed R1 job wakes the gateway and closes only the revoked user's Bearer-bound socket.
#[cfg(all(feature = "redis-cache", feature = "miniapp-sdk-oauth"))]
#[actix_web::test]
async fn should_close_consent_revoked_connection_on_committed_notification() {
    exercise_two_host_users(Scenario::ConsentRevocation { notify: true }).await;
}

/// A gateway without a notification bridge still enforces R1 on its PostgreSQL sweep.
#[cfg(feature = "miniapp-sdk-oauth")]
#[actix_web::test]
async fn should_close_consent_revoked_connection_on_postgres_sweep() {
    exercise_two_host_users(Scenario::ConsentRevocation { notify: false }).await;
}

/// Exercises the same authenticating fixture for delivery and session termination.
async fn exercise_two_host_users(scenario: Scenario) {
    let _env = UPDATES_ENV.lock().await;
    let url = pg_test_db::fresh_database_url("im_platform_live_dm");
    // This test binary owns the process-wide Updates factory settings. Open idle
    // connections on demand so the separate fixture databases fit the default PG limit.
    std::env::set_var("DATABASE_URL", &url);
    std::env::set_var("UPDATES_POOL_MIN_IDLE", "0");
    let service_pool = Pool::builder()
        .max_size(4)
        .min_idle(Some(0))
        .build(ConnectionManager::new(url.clone()))
        .unwrap();
    let auth_url = format!("{url}&options=-c%20role%3Dmp_auth_app");
    let auth_pool = Pool::builder()
        .max_size(3)
        .min_idle(Some(0))
        .build(ConnectionManager::new(auth_url.clone()))
        .unwrap();
    let im_pool = Pool::builder()
        .max_size(4)
        .min_idle(Some(0))
        .build(ConnectionManager::new(format!(
            "{url}&options=-c%20role%3Dab_im_app"
        )))
        .unwrap();
    let mut seed = PgConnection::establish(&url).unwrap();
    let mut auth = PgConnection::establish(&auth_url).unwrap();
    let tenant_id = Uuid::now_v7();
    let host_app_id = Uuid::now_v7();
    seed.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant_id}', 'IM Delivery', 'im-delivery.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
         VALUES ('{host_app_id}', '{tenant_id}', '{HOST_REF}', 'Online test host', ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant_id}', {APP_ID}, '{host_app_id}', 'sandbox');"
    )).unwrap();
    let consent_app = scenario
        .revokes_consent()
        .then(|| seed_consent_application(&mut seed, tenant_id, host_app_id));
    let secret = [0x29; 32];
    let clock = Arc::new(SystemClock);
    let gateway_config = ProtocolServerConfig {
        wire2_envelope_hosts: vec![Wire2EnvelopeHost {
            app_ref: HOST_REF.into(),
            app_id: APP_ID,
            tenant_id,
        }],
        platform_session_authenticator: Some(Arc::new(PlatformSessionAuthenticator::new(
            im_pool.clone(),
            &secret,
            clock.clone(),
        ))),
        ..Default::default()
    };
    let create_gateway = || {
        let config = gateway_config.clone();
        let im_pool = im_pool.clone();
        let gateway_pool = if scenario.requires_peers() {
            im_pool.clone()
        } else {
            service_pool.clone()
        };
        async move {
            let mut protocol = ProtocolServer::new_with_storage(
                config,
                Arc::new(SharedServerStorage::new(Arc::new(
                    im_protocol::server::InMemoryServerStorage::new(),
                ))),
            )
            .await
            .unwrap();
            protocol.set_device_profile_pool(im_pool);
            let connections = Arc::new(OnlineConnectionManager::new());
            wire2_socket::register_public_gateway_with_connections(
                &mut protocol,
                Arc::new(DatabaseManager::with_diesel_pool(gateway_pool)),
                connections.clone(),
            )
            .await;
            (Arc::new(protocol), connections)
        }
    };
    let (protocol, connections) = create_gateway().await;
    let message_server = Arc::clone(protocol.message_server());
    let pinned = message_server
        .read()
        .await
        .key_manager()
        .pinned_key()
        .unwrap();
    let consumer = protocol
        .updates_manager()
        .build_event_consumer()
        .unwrap()
        .with_push_delivery(Arc::new(ConnectionManagerPushBridge::new(message_server)));
    #[cfg(feature = "redis-cache")]
    let mut bridge = if scenario.notifies_revocation() {
        use mp_infra::cache::{CacheClient, CacheKeyspace};
        use mp_server::oauth_revocation::IM_REVOCATION_CHANNEL;
        let endpoint = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let keys = CacheKeyspace::new("test", Some(&Uuid::new_v4().simple().to_string())).unwrap();
        let cache = CacheClient::open(&endpoint, keys).unwrap();
        let receipts = cache.subscribe(IM_REVOCATION_CHANNEL).await.unwrap();
        protocol.set_platform_revocation_cache(cache.clone());
        let (worker, context) = attach_revocation_worker(&url, &service_pool, cache.clone()).await;
        Some((worker, context, cache, receipts))
    } else {
        None
    };
    #[cfg(feature = "redis-cache")]
    let remote = if scenario.uses_peer_gateway() {
        use mp_infra::cache::{CacheClient, CacheKeyspace};
        use mp_infra::redis_state::RedisStateClient;
        use mp_server::cluster::RedisClusterRegistry;

        let endpoint = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let prefix = format!("call-{}:", Uuid::new_v4().simple());
        let keys = CacheKeyspace::new("test", Some(&prefix)).unwrap();
        let channel = keys.key("mp:im:cluster:push").unwrap();
        let cache = CacheClient::open(&endpoint, keys).unwrap();
        let (remote, remote_connections) = create_gateway().await;
        for (node, protocol) in [(10, &protocol), (11, &remote)] {
            let registry = RedisClusterRegistry::new(
                &endpoint,
                &format!("{prefix}mp:im:cluster"),
                node,
                format!("node-{node}"),
                2,
            )
            .unwrap();
            protocol.set_redis_cluster_push(node, cache.clone(), Arc::new(registry));
            protocol.start_shared().await.unwrap();
        }
        let mut redis = RedisStateClient::open(&endpoint)
            .unwrap()
            .connect()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while redis.publish(channel.as_str(), b"").unwrap() != 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("both gateways subscribe before sending updates");
        let server_key = remote
            .message_server()
            .read()
            .await
            .key_manager()
            .pinned_key()
            .unwrap();
        let socket_server =
            wire2_socket::start_socket_server_with_connections(remote.clone(), remote_connections)
                .await;
        Some((remote, socket_server, server_key))
    } else {
        None
    };
    // Revocation scenarios drive the production workers. The delivery and call fixtures
    // either pump their consumer explicitly or start both clustered gateways above.
    if !scenario.sends_dm() && !scenario.call_signaling() {
        protocol.start_shared().await.unwrap();
    }
    let gateway =
        wire2_socket::start_socket_server_with_connections(Arc::clone(&protocol), connections)
            .await;

    let keys = tempfile::tempdir().unwrap();
    let wrap_file = keys.path().join("wrapper");
    let signing_file = keys.path().join("certificate");
    std::fs::write(&wrap_file, [0x17; 32]).unwrap();
    std::fs::write(&signing_file, [0x31; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &wrap_file).unwrap());
    let config = AppConfig::load_from(
        keys.path(),
        &[
            ("KMS_BACKEND".into(), "local".into()),
            (
                "DEVICE_CERT_SIGNING_KEY_REF".into(),
                format!("local:{}", signing_file.display()),
            ),
        ]
        .into_iter()
        .collect(),
    )
    .unwrap();
    let signer = Arc::new(
        config
            .kms
            .open_device_certificate_key("development")
            .unwrap()
            .unwrap(),
    );
    if scenario.requires_peers() {
        DeviceCertificateKeyRepository::activate(
            &mut seed,
            "fixture:call-signaling",
            &signer.public_key(),
            Utc::now(),
        )
        .unwrap();
    }
    let issuer = ImCredentialService::new(
        auth_pool.clone(),
        TenantKeyService::new(auth_pool.clone(), kms, "local:test-wrap"),
        DeviceCertificateService::new(auth_pool.clone(), signer, clock.clone()),
        &secret,
        ImCredentialSettings::new(
            "wss://im.example.test/ws".to_owned(),
            pinned.public,
            "sandbox",
            600,
        )
        .unwrap(),
        clock.clone(),
    );
    let mut chains = SurfaceChains::offline();
    chains.features.im = true;
    let mut served = BTreeSet::from([Surface::OAuth]);
    if consent_app.is_some() {
        served.insert(Surface::Open);
    }
    let oauth = test::init_service(
        App::new()
            .app_data(web::Data::new(
                mp_server::surfaces::oauth_jwks::JwksRuntime::new(
                    auth_pool.clone(),
                    clock.clone(),
                    None,
                ),
            ))
            .app_data(web::Data::new(DeviceSessionVerifier::new(auth_pool, clock)))
            .app_data(web::Data::new(issuer))
            .configure(|cfg| surfaces::configure(cfg, &served, &chains, surfaces::mount_all)),
    )
    .await;

    let mut users = Vec::new();
    let mut registrations = Vec::new();
    let mut device_tokens = Vec::new();
    let mut authorizations = Vec::new();
    let mut consent_resume = Vec::new();
    for (index, name) in ["sender", "recipient"].into_iter().enumerate() {
        let signer = SigningKey::from_bytes(&[index as u8 + 31; 32]);
        let device = bind_user(
            &mut seed,
            &mut auth,
            DeviceScope {
                tenant_id,
                host_app_id,
            },
            name,
            &signer,
        );
        let noise_private = [index as u8 + 61; 32];
        let public_key = x25519_public(&noise_private);
        let input = mp_kernel::im_device_proof::signing_input(&device.hash(), &public_key);
        let mut request = test::TestRequest::post()
            .uri("/oauth2/im:credentials")
            .insert_header(("X-Wire2-Device-Key", hex::encode(public_key)))
            .insert_header((
                "X-Wire2-Device-Proof",
                hex::encode(signer.sign(&input).to_bytes()),
            ))
            .set_json(serde_json::json!({}));
        request = if let Some((app, client)) = &consent_app {
            let id = Uuid::now_v7();
            let digest = hex::encode(device.hash());
            assert_eq!(
                diesel::sql_query(format!(
                    "INSERT INTO mp_auth.consent (id,tenant_id,user_id,miniapp_id,scopes)
                 SELECT '{id}',tenant_id,user_id,'{app}',ARRAY['im.session']
                 FROM mp_auth.device_session WHERE token_hash = decode('{digest}','hex')"
                ))
                .execute(&mut seed)
                .unwrap(),
                1
            );
            let device_auth = format!("Device {}", device.expose());
            let authorized = test::call_service(
                &oauth,
                test::TestRequest::post()
                    .uri("/oauth2/authorize")
                    .insert_header((header::AUTHORIZATION, device_auth.as_str()))
                    .set_json(serde_json::json!({
                        "client_id": client, "scope": "openid im.session", "prompt": "none",
                        "code_challenge": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
                        "code_challenge_method": "S256"
                    }))
                    .to_request(),
            )
            .await;
            assert_eq!(authorized.status().as_u16(), 200);
            let response: Value = test::read_body_json(authorized).await;
            let code = response["data"]["code"].as_str().expect("issued SDK code");
            let tokens = test::call_service(
                &oauth,
                test::TestRequest::post()
                    .uri("/oauth2/token")
                    .insert_header((header::AUTHORIZATION, device_auth.as_str()))
                    .set_form([
                        ("grant_type", "authorization_code"),
                        ("client_id", client.as_str()),
                        ("code", code),
                        (
                            "code_verifier",
                            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
                        ),
                    ])
                    .to_request(),
            )
            .await;
            assert_eq!(tokens.status().as_u16(), 200);
            let tokens: Value = test::read_body_json(tokens).await;
            let bearer = format!("Bearer {}", tokens["access_token"].as_str().unwrap());
            let request = request
                .insert_header((header::AUTHORIZATION, bearer.as_str()))
                .insert_header(("X-Device-Session", device.expose()));
            authorizations.push((id, bearer));
            request
        } else {
            request.insert_header((header::AUTHORIZATION, format!("Device {}", device.expose())))
        };
        let response = test::call_service(&oauth, request.to_request()).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "exchange credentials for {name}"
        );
        let response: Value = test::read_body_json(response).await;
        let credentials = &response["data"];
        assert_eq!(credentials["im_app_id"], APP_ID.to_string());
        let user_id = credentials["im_user_id"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let device_id = credentials["im_device_id"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        #[cfg(feature = "redis-cache")]
        let (socket_server, server_key) = remote
            .as_ref()
            .filter(|_| index == 1)
            .map_or((&gateway, pinned), |(_, gateway, key)| (gateway, *key));
        #[cfg(not(feature = "redis-cache"))]
        let (socket_server, server_key) = (&gateway, pinned);
        let socket_url = socket_server.url("/ws");
        let (_, mut socket) = awc::Client::new().ws(&socket_url).connect().await.unwrap();
        let handshake = ClientHandshakeConfig {
            server_key,
            app_ref: HOST_REF.into(),
            client_build: "platform-online-delivery-test".into(),
            transport: TransportKind::Wss,
            client_static_private: noise_private,
            offer: ClientOffer {
                capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
                ..Default::default()
            },
            rekey: Default::default(),
        };
        let authentication = ClientAuth {
            access_token: credentials["protocol_token"].as_str().unwrap().into(),
            ..Default::default()
        };
        let (status, state, session) = wire2_socket::open_wire_with_state(
            &mut socket,
            handshake.clone(),
            authentication.clone(),
        )
        .await;
        assert_eq!(
            status,
            session_state::AUTHENTICATED,
            "{name}: {:?}",
            state.reason
        );
        if scenario.revokes_consent() && index == 0 {
            assert!(!state.resume_token.is_empty());
            consent_resume = state.resume_token;
        }
        call(
            &mut socket,
            &session,
            1,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await;
        if scenario.requires_peers() {
            let endpoint_id = format!("call-endpoint-{index}");
            let endpoint_sig = signer.sign(endpoint_id.as_bytes()).to_bytes().to_vec();
            let registration = P2pPeerRegisterRequest {
                peer: Some(P2pDevicePeer {
                    app_id: APP_ID,
                    account_id: user_id,
                    device_id,
                    endpoint: Some(P2pEndpointInfo {
                        endpoint_id,
                        endpoint_ticket: "fixture-ticket".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ttl_seconds: 60,
                device_cert: credentials["device_certificate"].as_str().unwrap().into(),
                endpoint_sig,
            }
            .encode_to_vec();
            call(
                &mut socket,
                &session,
                7,
                ApiMethodId::ApiP2pPeerregister,
                registration.clone(),
            )
            .await;
            registrations.push(registration);
            device_tokens.push(device);
        }
        users.push((
            user_id,
            device_id,
            socket,
            session,
            (socket_url, handshake, authentication),
        ));
    }
    let [(sender, sender_device, sender_socket, sender_session, sender_reconnect), (recipient, recipient_device, recipient_socket, recipient_session, reconnect)] =
        users.as_mut_slice()
    else {
        panic!("two users connected")
    };
    assert_ne!(sender, recipient);
    assert_ne!(sender_device, recipient_device);

    if scenario == Scenario::PeerRevocationCommitOrder {
        // Hold the first insert open until the gateway has advanced past its ID.
        let mut delayed = PgConnection::establish(&url).unwrap();
        delayed.batch_execute("BEGIN").unwrap();
        let insert = |device| {
            format!(
                "INSERT INTO ab_im.p2p_peer_revocation_events (tenant_id,app_id,account_id,device_id)
                 VALUES ('{tenant_id}',{APP_ID},{sender},{device})"
            )
        };
        delayed.batch_execute(&insert(101)).unwrap();
        seed.batch_execute(&insert(102)).unwrap();
        let expiry = |kind| match kind {
            uk_update::Kind::UpdateP2pPeerExpired(update) => update.peer,
            _ => None,
        };
        let first = read_update(
            recipient_socket,
            recipient_session,
            Duration::from_secs(4),
            expiry,
        )
        .await;
        assert_eq!(first.device_id, 102);

        delayed.batch_execute("COMMIT").unwrap();

        let late = read_update(
            recipient_socket,
            recipient_session,
            Duration::from_secs(14),
            expiry,
        )
        .await;
        assert_eq!(
            (late.app_id, late.account_id, late.device_id),
            (APP_ID, *sender, 101)
        );
        close_socket(sender_socket).await;
        close_socket(recipient_socket).await;
        gateway.stop().await;
        protocol.request_shutdown().await.unwrap();
        return;
    }

    if scenario == Scenario::PeerCertificateRevocation {
        use mp_server::p2p::peer_revocation::{
            recent_revocations_for_app, P2pPeerRevocationWorker,
        };
        use mp_server::roles::RoleSet;
        use mp_server::worker::{start_for_roles, Worker, WorkerCtx, WorkerError};
        use tokio_util::sync::CancellationToken;

        let list_request = P2pPeerListRequest {
            app_id: APP_ID,
            account_id: 0,
            online_only: true,
        }
        .encode_to_vec();
        let before = call(
            recipient_socket,
            recipient_session,
            8,
            ApiMethodId::ApiP2pPeerlist,
            list_request.clone(),
        )
        .await;
        assert_eq!(
            P2pPeerListResponse::decode(before.as_slice())
                .unwrap()
                .peers
                .len(),
            2
        );

        let worker_login = format!("p2p_peer_worker_{}", Uuid::now_v7().simple());
        seed.batch_execute(&format!(
            "CREATE ROLE {worker_login} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_platform_app TO {worker_login};
             GRANT ab_im_worker TO {worker_login} WITH INHERIT FALSE, SET TRUE;"
        ))
        .unwrap();
        let mut worker_url = url::Url::parse(&url).unwrap();
        worker_url.set_username(&worker_login).unwrap();
        worker_url.set_password(None).unwrap();
        let worker_pool = Pool::builder()
            .max_size(2)
            .build(ConnectionManager::new(worker_url.as_str()))
            .unwrap();
        // Observe the first completed tick so rotation exercises the next scheduled sweep.
        struct ObservedWorker {
            inner: P2pPeerRevocationWorker,
            completed: tokio::sync::mpsc::UnboundedSender<usize>,
        }
        #[async_trait::async_trait]
        impl Worker for ObservedWorker {
            fn name(&self) -> &'static str {
                self.inner.name()
            }
            fn domain(&self) -> &'static str {
                self.inner.domain()
            }
            fn interval(&self) -> Duration {
                self.inner.interval()
            }
            async fn tick(&self, context: &WorkerCtx) -> Result<usize, WorkerError> {
                let handled = self.inner.tick(context).await?;
                let _ = self.completed.send(handled);
                Ok(handled)
            }
        }
        let (completed, mut ticks) = tokio::sync::mpsc::unbounded_channel();
        let worker: Arc<dyn Worker> = Arc::new(ObservedWorker {
            inner: P2pPeerRevocationWorker::default(),
            completed,
        });
        let cancel = CancellationToken::new();
        let _cancel_on_exit = cancel.clone().drop_guard();
        let tasks = start_for_roles(
            &RoleSet::parse("worker").unwrap(),
            &[worker],
            worker_pool,
            cancel.clone(),
        );
        tokio::time::timeout(Duration::from_secs(3), ticks.recv())
            .await
            .expect("first scheduled worker tick")
            .unwrap();
        let replacement = SigningKey::from_bytes(&[0x6c; 32]);
        let changed = diesel::sql_query(format!(
            "UPDATE mp_auth.device_key SET public_key=decode('{}','hex')
             WHERE state='active' AND id=(SELECT device_key_id FROM ab_im.device_ids WHERE device_id={sender_device})",
            hex::encode(replacement.verifying_key().to_bytes())
        )).execute(&mut seed).unwrap();
        assert_eq!(
            changed, 1,
            "the device key remains active but its old certificate is invalid"
        );
        let started = std::time::Instant::now();
        assert_eq!(
            call_result(
                sender_socket,
                sender_session,
                8,
                ApiMethodId::ApiP2pPeerregister,
                registrations[0].clone()
            )
            .await,
            Err(error_code::PERMISSION_DENIED as i32)
        );
        let now = Utc::now().timestamp_millis();
        let put = P2pMailboxPutBatchRequest {
            items: vec![P2pMailboxItem {
                app_id: APP_ID,
                item_id: "rotated-proof-test".into(),
                sender_account_id: *sender,
                sender_device_id: *sender_device,
                target_account_id: *recipient,
                target_device_id: *recipient_device,
                payload_type: P2pPayloadTypeValue::P2pPayloadEncryptedMessage as i32,
                encrypted_payload: vec![1],
                created_at: now,
                expires_at: now + 60_000,
                ..Default::default()
            }],
        }
        .encode_to_vec();
        assert_eq!(
            call_result(
                sender_socket,
                sender_session,
                9,
                ApiMethodId::ApiP2pMailboxputbatch,
                put.clone()
            )
            .await,
            Err(error_code::PERMISSION_DENIED as i32)
        );
        let invalidated = read_update(
            recipient_socket,
            recipient_session,
            Duration::from_secs(58),
            |kind| match kind {
                uk_update::Kind::UpdateP2pPeerExpired(update) => Some(update),
                _ => None,
            },
        )
        .await;
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(60),
            "invalidation took {elapsed:?}"
        );
        eprintln!("same-host peer invalidation received after {elapsed:.2?}");
        let invalidated = invalidated.peer.unwrap();
        assert_eq!(
            (
                invalidated.app_id,
                invalidated.account_id,
                invalidated.device_id
            ),
            (APP_ID, *sender, *sender_device)
        );
        let after = call(
            recipient_socket,
            recipient_session,
            9,
            ApiMethodId::ApiP2pPeerlist,
            list_request,
        )
        .await;
        let peers = P2pPeerListResponse::decode(after.as_slice()).unwrap().peers;
        assert_eq!(
            peers.iter().map(|peer| peer.device_id).collect::<Vec<_>>(),
            [*recipient_device]
        );
        let device_token = &device_tokens[0];
        let (_, handshake, _) = sender_reconnect;
        let x25519 = x25519_public(&handshake.client_static_private);
        let proof = mp_kernel::im_device_proof::signing_input(&device_token.hash(), &x25519);
        let renewed = test::call_service(
            &oauth,
            test::TestRequest::post()
                .uri("/oauth2/im:credentials")
                .insert_header((
                    header::AUTHORIZATION,
                    format!("Device {}", device_token.expose()),
                ))
                .insert_header(("X-Wire2-Device-Key", hex::encode(x25519)))
                .insert_header((
                    "X-Wire2-Device-Proof",
                    hex::encode(replacement.sign(&proof).to_bytes()),
                ))
                .set_json(serde_json::json!({}))
                .to_request(),
        )
        .await;
        assert_eq!(renewed.status().as_u16(), 200);
        let renewed: Value = test::read_body_json(renewed).await;
        let mut registration = P2pPeerRegisterRequest::decode(registrations[0].as_slice()).unwrap();
        registration.device_cert = renewed["data"]["device_certificate"]
            .as_str()
            .unwrap()
            .into();
        let endpoint = &registration
            .peer
            .as_ref()
            .unwrap()
            .endpoint
            .as_ref()
            .unwrap()
            .endpoint_id;
        registration.endpoint_sig = replacement.sign(endpoint.as_bytes()).to_bytes().to_vec();
        call(
            sender_socket,
            sender_session,
            10,
            ApiMethodId::ApiP2pPeerregister,
            registration.encode_to_vec(),
        )
        .await;
        call(
            sender_socket,
            sender_session,
            11,
            ApiMethodId::ApiP2pMailboxputbatch,
            put,
        )
        .await;
        assert!(
            recent_revocations_for_app(&im_pool, APP_ID, 0)
                .await
                .unwrap()
                .is_empty(),
            "a queued invalidation must not hide an already renewed peer"
        );
        cancel.cancel();
        for task in tasks {
            task.await.unwrap();
        }
        close_socket(sender_socket).await;
        close_socket(recipient_socket).await;
        gateway.stop().await;
        protocol.request_shutdown().await.unwrap();
        return;
    }

    if scenario.call_signaling() {
        let call_id = "online-certified-call";
        let offer = b"opaque-encrypted-offer".to_vec();
        let request = |call_id: &str| {
            P2pCallRequestRequest {
                app_id: APP_ID,
                call_id: call_id.into(),
                caller_account_id: *sender,
                caller_device_id: *sender_device,
                targets: vec![P2pCallDeviceTarget {
                    peer: Some(P2pDevicePeer {
                        app_id: APP_ID,
                        account_id: *recipient,
                        device_id: *recipient_device,
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                encrypted_offer: offer.clone(),
            }
            .encode_to_vec()
        };
        let response = call(
            sender_socket,
            sender_session,
            8,
            ApiMethodId::ApiP2pCallrequest,
            request(call_id),
        )
        .await;
        let response = P2pCallRequestResponse::decode(response.as_slice()).unwrap();
        let [ack] = response.delivery_acks.as_slice() else {
            panic!("one target receipt")
        };
        assert_eq!(ack.route, P2pRouteValue::P2pRouteRelay as i32);
        let signal = read_update(
            recipient_socket,
            recipient_session,
            Duration::from_secs(3),
            |kind| match kind {
                uk_update::Kind::UpdateP2pCallSignal(update) => update.signal,
                _ => None,
            },
        )
        .await;
        assert_eq!(signal.call_id, call_id);
        assert_eq!(signal.encrypted_signal, offer);
        assert_eq!(
            (signal.target_account_id, signal.target_device_id),
            (*recipient, *recipient_device)
        );
        let mailbox = call(
            recipient_socket,
            recipient_session,
            8,
            ApiMethodId::ApiP2pMailboxgetstate,
            P2pMailboxGetStateRequest {
                app_id: APP_ID,
                account_id: *recipient,
                device_id: *recipient_device,
            }
            .encode_to_vec(),
        )
        .await;
        let mailbox = P2pMailboxGetStateResponse::decode(mailbox.as_slice()).unwrap();
        assert_eq!(mailbox.state.unwrap().pending_count, 0);
        let state = call(
            recipient_socket,
            recipient_session,
            9,
            ApiMethodId::ApiP2pCallgetstate,
            P2pCallGetStateRequest {
                call_id: call_id.into(),
                app_id: APP_ID,
                account_id: *recipient,
            }
            .encode_to_vec(),
        )
        .await;
        assert_eq!(
            P2pCallGetStateResponse::decode(state.as_slice())
                .unwrap()
                .state,
            "ringing"
        );
        call(
            recipient_socket,
            recipient_session,
            10,
            ApiMethodId::ApiP2pCallreject,
            P2pCallRejectRequest {
                call_id: call_id.into(),
                app_id: APP_ID,
                account_id: *recipient,
                device_id: *recipient_device,
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .await;
        let rejected = read_update(
            sender_socket,
            sender_session,
            Duration::from_secs(3),
            |kind| match kind {
                uk_update::Kind::UpdateP2pCallState(update) => Some(update),
                _ => None,
            },
        )
        .await;
        assert_eq!(
            (rejected.call_id.as_str(), rejected.state.as_str()),
            (call_id, "rejected")
        );
        let hangup_call_id = "online-hangup-call";
        call(
            sender_socket,
            sender_session,
            9,
            ApiMethodId::ApiP2pCallrequest,
            request(hangup_call_id),
        )
        .await;
        call(
            sender_socket,
            sender_session,
            10,
            ApiMethodId::ApiP2pCallhangup,
            P2pCallHangupRequest {
                call_id: hangup_call_id.into(),
                app_id: APP_ID,
                account_id: *sender,
                device_id: *sender_device,
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .await;
        let ended = read_update(
            recipient_socket,
            recipient_session,
            Duration::from_secs(3),
            |kind| match kind {
                uk_update::Kind::UpdateP2pCallState(update) => Some(update),
                _ => None,
            },
        )
        .await;
        assert_eq!(
            (ended.call_id.as_str(), ended.state.as_str()),
            (hangup_call_id, "ended")
        );
        close_socket(recipient_socket).await;
        let response = call(
            sender_socket,
            sender_session,
            12,
            ApiMethodId::ApiP2pCallrequest,
            request("offline-certified-call"),
        )
        .await;
        let response = P2pCallRequestResponse::decode(response.as_slice()).unwrap();
        let [ack] = response.delivery_acks.as_slice() else {
            panic!("one offline receipt")
        };
        assert!(ack.success);
        assert_eq!(ack.route, P2pRouteValue::P2pRouteMailbox as i32);
        let offline_call_id = "offline-certified-call";
        let end_offline_call = P2pCallHangupRequest {
            call_id: offline_call_id.into(),
            app_id: APP_ID,
            account_id: *sender,
            device_id: *sender_device,
            ..Default::default()
        }
        .encode_to_vec();
        // Charge the existing offer at the quota so the additional terminal write fails atomically.
        let offer_match = format!(
            "app_id = {APP_ID} AND target_account_id = {recipient} AND target_device_id = {recipient_device}
             AND item_id LIKE 'call:offline-certified-call:%'"
        );
        seed.batch_execute(&format!(
            "UPDATE ab_im.p2p_mailbox_items
            SET size_bytes = 104857600 WHERE {offer_match}"
        ))
        .unwrap();
        assert_eq!(
            call_result(
                sender_socket,
                sender_session,
                13,
                ApiMethodId::ApiP2pCallhangup,
                end_offline_call.clone()
            )
            .await,
            Err(400)
        );
        let state = call(
            sender_socket,
            sender_session,
            14,
            ApiMethodId::ApiP2pCallgetstate,
            P2pCallGetStateRequest {
                call_id: offline_call_id.into(),
                app_id: APP_ID,
                account_id: *sender,
            }
            .encode_to_vec(),
        )
        .await;
        assert_eq!(
            P2pCallGetStateResponse::decode(state.as_slice())
                .unwrap()
                .state,
            "ringing"
        );
        seed.batch_execute(&format!(
            "UPDATE ab_im.p2p_mailbox_items
            SET size_bytes = octet_length(encrypted_payload) WHERE {offer_match}"
        ))
        .unwrap();
        call(
            sender_socket,
            sender_session,
            15,
            ApiMethodId::ApiP2pCallhangup,
            end_offline_call,
        )
        .await;

        let (url, handshake, auth) = reconnect;
        let (_, mut reconnected) = awc::Client::new().ws(url.as_str()).connect().await.unwrap();
        let (status, session) =
            wire2_socket::open_wire(&mut reconnected, handshake.clone(), auth.clone()).await;
        assert_eq!(status, session_state::AUTHENTICATED);
        call(
            &mut reconnected,
            &session,
            1,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await;
        let legacy = call(
            &mut reconnected,
            &session,
            2,
            ApiMethodId::ApiP2pMailboxpull,
            P2pMailboxPullRequest {
                app_id: APP_ID,
                account_id: *recipient,
                device_id: *recipient_device,
                limit: 1,
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .await;
        let legacy = P2pMailboxPullResponse::decode(legacy.as_slice()).unwrap();
        assert_eq!(legacy.items.len(), 1);
        assert_eq!(
            legacy.items[0].payload_type,
            P2pPayloadTypeValue::P2pPayloadCallSignal as i32
        );

        let (requests, mut pending) = tokio::sync::mpsc::channel::<MailboxRpcRequest>(1);
        let socket_worker = actix_web::rt::spawn(async move {
            let mut id = 3;
            while let Some(request) = pending.recv().await {
                let reply = call(
                    &mut reconnected,
                    &session,
                    id,
                    request.method,
                    request.payload,
                )
                .await;
                request
                    .reply
                    .send(reply)
                    .expect("SDK awaits mailbox response");
                id += 1;
            }
            close_socket(&mut reconnected).await;
        });
        let rpc = Arc::new(Wire2MailboxRpc { requests });
        let storage = MemoryP2pStorage::new(APP_ID);
        let sdk = P2pMailboxSyncService::new(
            rpc.clone(),
            storage.clone(),
            P2pMailboxSyncConfig {
                app_id: APP_ID,
                account_id: *recipient,
                device_id: *recipient_device,
                limit: 10,
                now_ms: Utc::now().timestamp_millis() as u64,
            },
        );
        let sync = sdk.sync_once().await.unwrap();
        assert_eq!(sync.acked_count, 3);
        let terminal = storage
            .get_call_state(offline_call_id)
            .await
            .unwrap()
            .expect("reconnected SDK received terminal state");
        assert_eq!(terminal.state, P2pCallState::Ended);
        assert_eq!(sdk.sync_once().await.unwrap().pulled_count, 0);
        drop(sdk);
        drop(rpc);
        socket_worker.await.unwrap();
        close_socket(sender_socket).await;
        gateway.stop().await;
        #[cfg(feature = "redis-cache")]
        if let Some((remote, socket_server, _)) = remote {
            socket_server.stop().await;
            remote.request_shutdown().await.unwrap();
            protocol.request_shutdown().await.unwrap();
        }
        return;
    }

    if !scenario.sends_dm() {
        let scope = DeviceScope {
            tenant_id,
            host_app_id,
        };
        #[cfg(feature = "redis-cache")]
        if let Some((_, _, cache, receipts)) = &mut bridge {
            use mp_server::oauth_revocation::IM_REVOCATION_CHANNEL;
            cache
                .connect()
                .await
                .unwrap()
                .publish(
                    IM_REVOCATION_CHANNEL,
                    br#"{"job_id":1,"reason":"host_session_revoked"}"#,
                )
                .await
                .unwrap();
            // The observer consumes the forged notification while the device authority is still active.
            tokio::time::timeout(Duration::from_secs(2), receipts.next_payload())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
            call(
                sender_socket,
                sender_session,
                2,
                ApiMethodId::ApiUpdatesGetstate,
                Vec::new(),
            )
            .await;
        }
        let expected_reason = if scenario.revokes_consent() {
            let (id, bearer) = &authorizations[0];
            let response = test::call_service(
                &oauth,
                test::TestRequest::delete()
                    .uri(&format!("/v1/open/authorizations/{id}?view=app"))
                    .insert_header((header::HOST, CONSENT_ISSUER))
                    .insert_header((header::AUTHORIZATION, bearer.as_str()))
                    .to_request(),
            )
            .await;
            assert_eq!(response.status().as_u16(), 200);
            "consent_revoked"
        } else {
            assert!(HostSessionRepository::revoke(&mut auth, scope, "sender", Utc::now()).unwrap());
            "host_session_revoked"
        };
        let committed_at = tokio::time::Instant::now();
        #[cfg(feature = "redis-cache")]
        if let Some((worker, context, _, receipts)) = &mut bridge {
            use mp_server::worker::Worker;
            assert_eq!(worker.tick(context).await.unwrap(), 0);
            let payload = tokio::time::timeout(Duration::from_secs(2), receipts.next_payload())
                .await
                .expect("committed revocation should appear on the IM notification channel")
                .unwrap()
                .unwrap();
            let receipt: Value = serde_json::from_slice(&payload).unwrap();
            assert!(receipt["job_id"].as_i64().unwrap() > 0);
            assert_eq!(receipt["reason"], expected_reason);
        }
        let deadline = Duration::from_secs(if scenario.notifies_revocation() {
            5
        } else {
            35
        });
        let revoked =
            tokio::time::timeout(deadline.saturating_sub(committed_at.elapsed()), async {
                let mut revoked_state = false;
                while let Some(frame) = sender_socket.next().await {
                    match frame.unwrap() {
                        Frame::Binary(frame) => {
                            let opened = sender_session.open(&frame).unwrap();
                            for message in &opened.messages {
                                if let Some((session_state::REVOKED, state)) =
                                    im_protocol::wire2::auth::decode_session_state(message)
                                {
                                    assert_eq!(
                                        state.reason.unwrap().safe_message,
                                        "SESSION_REVOKED"
                                    );
                                    revoked_state = true;
                                }
                            }
                        }
                        Frame::Close(reason) => {
                            assert_eq!(reason.unwrap().code, awc::ws::CloseCode::Policy);
                            return revoked_state;
                        }
                        _ => {}
                    }
                }
                false
            })
            .await;
        let close_time = committed_at.elapsed();
        call(
            recipient_socket,
            recipient_session,
            2,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await;
        if scenario.revokes_consent() && matches!(revoked, Ok(true)) {
            let (socket_url, handshake, authentication) = sender_reconnect;
            let (_, mut retry) = awc::Client::new()
                .ws(socket_url.as_str())
                .connect()
                .await
                .unwrap();
            let (status, state, _) = wire2_socket::open_wire_with_state(
                &mut retry,
                handshake.clone(),
                authentication.clone(),
            )
            .await;
            assert_eq!(status, session_state::PENDING_AUTH);
            assert_eq!(state.reason.unwrap().safe_message, "CREDENTIALS_REJECTED");
            close_socket(&mut retry).await;

            let (_, mut retry) = awc::Client::new()
                .ws(socket_url.as_str())
                .connect()
                .await
                .unwrap();
            let (status, state, _) = wire2_socket::open_wire_with_state(
                &mut retry,
                handshake.clone(),
                ClientAuth {
                    resume_token: consent_resume,
                    ..Default::default()
                },
            )
            .await;
            assert_eq!(status, session_state::RESUME_REJECTED);
            assert_eq!(state.reason.unwrap().safe_message, "RESUME_TOKEN_UNKNOWN");
            close_socket(&mut retry).await;
            println!(
                "WIRE2_CONSENT_REVOCATION reason={expected_reason} close_ms={}",
                close_time.as_millis()
            );
        }
        if !matches!(revoked, Ok(true)) {
            close_socket(sender_socket).await;
        }
        close_socket(recipient_socket).await;
        gateway.stop().await;
        protocol.request_shutdown().await.unwrap();
        assert!(matches!(revoked, Ok(true)), "revoked sender must receive SESSION(REVOKED) then close within {deadline:?}, got {revoked:?}");
        return;
    }

    let request = MessagesSendRequest {
        envelopes: vec![MessageEnvelope {
            version: 1,
            random_id: 1001,
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: (*sender).min(*recipient),
                user_hi: (*sender).max(*recipient),
                ..Default::default()
            }),
            payload: Some(message_envelope::Payload::Plain(MessageContent {
                kind: Some(message_content::Kind::Text(TextContent {
                    text: TEXT.into(),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        }],
        ..Default::default()
    };
    let response = call(
        sender_socket,
        sender_session,
        2,
        ApiMethodId::ApiMessagesSend,
        request.encode_to_vec(),
    )
    .await;
    let receipt = MessagesSendResponse::decode(response.as_slice()).unwrap();
    let [receipt] = receipt.results.as_slice() else {
        panic!("one committed DM")
    };
    assert!(!receipt.duplicate);
    if scenario == Scenario::Delivery {
        assert!(consumer.consume_once_async(32).await > 0);
    }
    let delivered = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let opened = recipient_session
                .open(&wire2_socket::read_binary(recipient_socket).await)
                .unwrap();
            for frame in opened.outbound {
                recipient_socket
                    .send(WsMessage::Binary(frame.into()))
                    .await
                    .unwrap();
            }
            if let Some(envelope) = opened.messages.iter().find_map(message_envelope) {
                break envelope;
            }
        }
    })
    .await
    .expect("online recipient receives the DM");
    assert_eq!(delivered.sender_user_id, *sender);
    assert_eq!(delivered.sender_device_id, *sender_device);
    let Some(message_envelope::Payload::Plain(content)) = delivered.payload else {
        panic!("expected plaintext")
    };
    let Some(message_content::Kind::Text(text)) = content.kind else {
        panic!("expected text")
    };
    assert_eq!(text.text, TEXT);

    close_socket(sender_socket).await;
    close_socket(recipient_socket).await;
    gateway.stop().await;
    #[cfg(feature = "redis-cache")]
    if let Some((remote, socket_server, _)) = remote {
        socket_server.stop().await;
        remote.request_shutdown().await.unwrap();
        protocol.request_shutdown().await.unwrap();
    }
}
