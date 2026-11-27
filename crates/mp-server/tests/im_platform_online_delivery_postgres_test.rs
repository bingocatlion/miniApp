//! Platform OAuth and Wire2 acceptance for two online host accounts.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;
#[allow(dead_code)]
#[path = "support/wire2_socket.rs"]
mod wire2_socket;

use std::collections::BTreeSet;
use std::sync::Arc;

use actix_web::{http::header, test, web, App};
use awc::ws::{Frame, Message as WsMessage};
use chrono::Utc;
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::{Connection, PgConnection};
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use im_protocol::protocol::{
    api_response, message_content, message_envelope, uk_update, uk_updates, ApiMethodId,
    ApiRequest, ConversationKind, ConversationRef, MessageContent, MessageEnvelope,
    MessagesSendRequest, MessagesSendResponse, TextContent,
};
use im_protocol::wire2::{
    control::{session_state, ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2},
    keys::x25519_public,
    prologue::TransportKind,
    uk, ClientHandshakeConfig, Fields, SessionHandle, WireMessage,
};
use mp_kernel::ids::OpaqueToken;
use mp_server::config::AppConfig;
use mp_server::messaging::{
    protocol_server::{ProtocolServer, ProtocolServerConfig},
    protocol_storage::SharedServerStorage,
    push_bridge::ConnectionManagerPushBridge,
    wire2_auth::{PlatformSessionAuthenticator, Wire2EnvelopeHost},
};
use mp_server::repository::{
    diesel_impl::{
        device_binding::DeviceBindingRepository,
        device_key::DeviceScope,
        host_session::{HostSessionRepository, HostSessionRequest},
    },
    DatabaseManager,
};
use mp_server::roles::Surface;
use mp_server::security::kms::LocalKmsEnvelope;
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
        now,
    )
    .unwrap()
    .token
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
                    let Some(api_response::Result::Data(data)) = response.result else {
                        panic!("{method:?}: {response:?}");
                    };
                    assert!(response.success, "{method:?}");
                    return data;
                }
                Fields::Error { request_id, .. } if request_id == id => {
                    panic!(
                        "{method:?} rejected: {:?}",
                        uk::decode_status(&message).unwrap()
                    );
                }
                _ => {}
            }
        }
    }
}

/// Extracts the stored plaintext envelope from an online PTS notification.
fn message_envelope(push: &WireMessage) -> Option<MessageEnvelope> {
    let batch = uk::decode_push(push).ok()?;
    let updates = match batch.kind? {
        uk_updates::Kind::Updates(batch) => batch.updates,
        uk_updates::Kind::UpdatesCombined(batch) => batch.updates,
        uk_updates::Kind::UpdateShort(batch) => batch.update.into_iter().collect(),
        _ => return None,
    };
    updates.into_iter().find_map(|update| match update.kind? {
        uk_update::Kind::UpdateMessage(update) => update.message?.envelope,
        _ => None,
    })
}

/// Starts both platform sessions through OAuth and receives a committed DM on a live Noise connection.
#[actix_web::test]
async fn should_deliver_text_when_both_users_online() {
    let url = pg_test_db::fresh_database_url("im_platform_live_dm");
    // This test binary owns the process-wide Updates factory settings.
    std::env::set_var("DATABASE_URL", &url);
    let service_pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(url.clone()))
        .unwrap();
    let auth_url = format!("{url}&options=-c%20role%3Dmp_auth_app");
    let auth_pool = Pool::builder()
        .max_size(3)
        .build(ConnectionManager::new(auth_url.clone()))
        .unwrap();
    let im_pool = Pool::builder()
        .max_size(4)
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
    let secret = [0x29; 32];
    let clock = Arc::new(SystemClock);
    let mut protocol = ProtocolServer::new_with_storage(
        ProtocolServerConfig {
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
        },
        Arc::new(SharedServerStorage::new(Arc::new(
            im_protocol::server::InMemoryServerStorage::new(),
        ))),
    )
    .await
    .unwrap();
    protocol.set_device_profile_pool(im_pool);
    wire2_socket::register_public_gateway(
        &mut protocol,
        Arc::new(DatabaseManager::with_diesel_pool(service_pool)),
    )
    .await;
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
    let gateway = wire2_socket::start_socket_server(Arc::new(protocol)).await;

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
    let served = BTreeSet::from([Surface::OAuth]);
    let oauth = test::init_service(
        App::new()
            .app_data(web::Data::new(DeviceSessionVerifier::new(auth_pool, clock)))
            .app_data(web::Data::new(issuer))
            .configure(|cfg| surfaces::configure(cfg, &served, &chains, surfaces::mount_all)),
    )
    .await;

    let mut users = Vec::new();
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
        let response = test::call_service(
            &oauth,
            test::TestRequest::post()
                .uri("/oauth2/im:credentials")
                .insert_header((header::AUTHORIZATION, format!("Device {}", device.expose())))
                .insert_header(("X-Wire2-Device-Key", hex::encode(public_key)))
                .insert_header((
                    "X-Wire2-Device-Proof",
                    hex::encode(signer.sign(&input).to_bytes()),
                ))
                .set_json(serde_json::json!({}))
                .to_request(),
        )
        .await;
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
        let (_, mut socket) = awc::Client::new()
            .ws(gateway.url("/ws"))
            .connect()
            .await
            .unwrap();
        let (status, state, session) = wire2_socket::open_wire_with_state(
            &mut socket,
            ClientHandshakeConfig {
                server_key: pinned,
                app_ref: HOST_REF.into(),
                client_build: "platform-online-delivery-test".into(),
                transport: TransportKind::Wss,
                client_static_private: noise_private,
                offer: ClientOffer {
                    capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
                    ..Default::default()
                },
                rekey: Default::default(),
            },
            ClientAuth {
                access_token: credentials["protocol_token"].as_str().unwrap().into(),
                ..Default::default()
            },
        )
        .await;
        assert_eq!(
            status,
            session_state::AUTHENTICATED,
            "{name}: {:?}",
            state.reason
        );
        call(
            &mut socket,
            &session,
            1,
            ApiMethodId::ApiUpdatesGetstate,
            Vec::new(),
        )
        .await;
        users.push((user_id, device_id, socket, session));
    }
    let [(sender, sender_device, sender_socket, sender_session), (recipient, recipient_device, recipient_socket, recipient_session)] =
        users.as_mut_slice()
    else {
        panic!("two users connected")
    };
    assert_ne!(sender, recipient);
    assert_ne!(sender_device, recipient_device);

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
    assert!(consumer.consume_once_async(32).await > 0);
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

    for socket in [sender_socket, recipient_socket] {
        socket.send(WsMessage::Close(None)).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            while let Some(frame) = socket.next().await {
                if matches!(frame.unwrap(), Frame::Close(_)) {
                    break;
                }
            }
        })
        .await
        .expect("gateway closes the connection");
    }
    gateway.stop().await;
}
