//! Acceptance through the production Wire2 gateway, PostgreSQL and the Rust SDK store.

use super::welcome_acceptance::{issue_test_login, start_socket_server};
use super::{pg_test_db, Base, RECIPIENT, SENDER};
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::PgConnection;
use im_protocol::client::{ClientConfig, WireClientConfig};
use im_protocol::protocol::{
    message_content, message_envelope, ApiMethodId, ConversationKind, ConversationRef,
    MessageContent, MessageEnvelope, MessagesSendRequest, MessagesSendResponse, TextContent,
};
use im_protocol::server::InMemoryServerStorage;
use im_protocol::wire2::{
    self, control::MESSAGE_ENVELOPE_V2, DefaultAcceptPolicy, PinnedServerKey,
};
use mp_sdk_core::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::sdk_api::SdkApi;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::native_storage::RusqliteUpdatesStorage;
use mp_sdk_core::updates::{SdkUpdate, UpdateListener, UpdatesConfig, UpdatesStorage};
use mp_server::messaging::{
    gateway::{rate_limiter::RateLimitConfig, GatewayAuditLogger, MethodRegistry, RateLimiter},
    messages_stub_handlers::register_messages_with_envelope_runtime,
    protocol_server::{ProtocolServer, ProtocolServerConfig},
    protocol_storage::SharedServerStorage,
    push_bridge::ConnectionManagerPushBridge,
    updates_handlers::{UpdatesGetDifferenceHandler, UpdatesGetStateHandler},
};
use mp_server::repository::diesel_impl::DieselAuthRefreshSessionRepository;
use mp_server::repository::AuthSessionScope;
use mp_server::services::{auth::AuthService, billing_checker::NoOpBillingChecker};
use mp_server::updates::types::UpdatePartitionKey;
use prost::Message;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::timeout;
use uuid::Uuid;

/// Holds the SDK's authenticated main connection and the API using its receive loop.
struct ConnectedSdk {
    runtime: ProtocolClientRuntime,
    rpc: Arc<ProtocolClientRpcTransport>,
    api: SdkApi,
    store: Arc<RusqliteUpdatesStorage>,
}

/// Connects with a server-side persisted authorization and opens the SDK device store.
async fn connect_sdk(
    address: &str,
    pinned: PinnedServerKey,
    scope: &AuthSessionScope,
    private_key: [u8; 32],
    token: String,
    path: &Path,
) -> ConnectedSdk {
    let mut wire = WireClientConfig::new(pinned, "app_envelope_acceptance");
    wire.static_private_key = Some(private_key);
    wire.access_token = Some(token);
    wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        TransportConfig {
            server_url: address.into(),
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        },
        ClientConfig {
            wire: Some(wire),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    runtime.set_app_id(scope.app_id).unwrap();
    runtime.client().start().await.unwrap();
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    assert!(rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2));
    let store = Arc::new(
        RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), scope.app_id).unwrap(),
    );
    let api = SdkApi::with_updates_runtime(
        store.clone(),
        rpc.clone(),
        &UpdatesConfig {
            current_user_id: Some(scope.user_id),
            ..Default::default()
        },
    )
    .with_app_id(scope.app_id);
    runtime.start_receive_loop();
    ConnectedSdk {
        runtime,
        rpc,
        api,
        store,
    }
}

#[derive(Default)]
struct ReceivedMessage(Notify);

impl UpdateListener for ReceivedMessage {
    /// Observes the SDK message after it is committed and can be queried from SQLite.
    fn on_update(&self, update: SdkUpdate) {
        if matches!(update, SdkUpdate::NewMessage { .. }) {
            self.0.notify_one();
        }
    }
}

/// Sends one text envelope through the authenticated SDK transport and returns its assigned sequence.
async fn send_text(sdk: &ConnectedSdk, random_id: i64, text: &str) -> i64 {
    let bytes = sdk
        .rpc
        .call_with_response(
            ApiMethodId::ApiMessagesSend as i32,
            MessagesSendRequest {
                envelopes: vec![MessageEnvelope {
                    version: 1,
                    conversation: Some(ConversationRef {
                        kind: ConversationKind::Dm as i32,
                        user_lo: SENDER,
                        user_hi: RECIPIENT,
                        ..Default::default()
                    }),
                    random_id,
                    payload: Some(message_envelope::Payload::Plain(MessageContent {
                        kind: Some(message_content::Kind::Text(TextContent {
                            text: text.into(),
                            ..Default::default()
                        })),
                        ..Default::default()
                    })),
                    ..Default::default()
                }],
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .await
        .unwrap();
    let response = MessagesSendResponse::decode(bytes.as_slice()).unwrap();
    let [result] = response.results.as_slice() else {
        panic!("expected one result from messages.send");
    };
    result.key.as_ref().unwrap().conv_seq
}

/// Waits for the gateway's asynchronous write for this authenticated device.
async fn expect_device_presence(fixture: &Base, scope: &AuthSessionScope, presence: &str) {
    let query = format!(
        "SELECT count(*) AS n FROM ab_im.admin_user_devices
         WHERE tenant_id = '{}' AND app_id = {} AND user_id = {} AND device_id = {}
           AND status = 'active' AND capabilities::jsonb->>'lifecycle_status' = '{}'",
        scope.tenant_id, scope.app_id, scope.user_id, scope.device_id, presence,
    );
    timeout(Duration::from_secs(4), async {
        while fixture.count(&query) != 1 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected device presence {presence} in PostgreSQL"));
}

/// Receives one committed DM live and recovers the next after opening the same device database again.
#[actix_rt::test]
async fn should_apply_postgres_wire2_dm_push_and_offline_difference_in_the_sdk() {
    let (fixture, url) = Base::with_database_url("envelope_sdk_live");
    let tenant_id: Uuid = pg_test_db::DEFAULT_TEST_TENANT.parse().unwrap();
    let app_id = fixture.app_id;
    let initial_pts = i64::from(i32::MAX) + 10;
    let recipient_partition = UpdatePartitionKey::User {
        app_id,
        user_id: RECIPIENT,
    }
    .to_db_key();
    fixture.exec(&format!(
        "INSERT INTO public.tenants(id,name,domain)
         VALUES ('{tenant_id}','Envelope SDK','envelope-sdk.example') ON CONFLICT DO NOTHING;
         WITH participant AS (
             INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,host_app_id,host_user_id)
             SELECT m.tenant_id,'test_v2_sdk_' || u.id,'host',m.ab_app_id,u.id::text
             FROM ab_im.tenant_app_id_mappings m CROSS JOIN (VALUES ({SENDER}), ({RECIPIENT})) AS u(id)
             WHERE m.tenant_id='{tenant_id}' AND m.app_id={app_id}
             RETURNING id,tenant_id,host_user_id
         )
         INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
         SELECT id,tenant_id,host_user_id::bigint FROM participant;
         INSERT INTO ab_im.pts_counters (partition_key, counter_value)
         VALUES ('{recipient_partition}', {initial_pts});"
    ));
    let im_pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::<PgConnection>::new(format!(
            "{url}&options=-c%20role%3Dab_im_app"
        )))
        .unwrap();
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
        let mut server = protocol.message_server().write().await;
        let keys = server.key_manager();
        keys.set_accept_policy(Arc::new(DefaultAcceptPolicy {
            capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
            ..Default::default()
        }));
        let pinned = keys.pinned_key().unwrap();
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );
        register_messages_with_envelope_runtime(
            &mut registry,
            im_pool.clone(),
            fixture.manager.clone(),
            Arc::new(NoOpBillingChecker),
        );
        let rpc = server.rpc_server_mut();
        for handler in registry.take_handlers() {
            rpc.register_handler(handler);
        }
        rpc.register_handler(Box::new(
            UpdatesGetStateHandler::new(fixture.manager.clone())
                .with_envelope_pool(im_pool.clone()),
        ));
        rpc.register_handler(Box::new(
            UpdatesGetDifferenceHandler::new(fixture.manager.clone()).with_envelope_pool(im_pool),
        ));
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
    let server = start_socket_server(Arc::new(protocol)).await;
    let address = server.url("/ws").replacen("http://", "ws://", 1);
    let make_scope = |user_id, private_key| AuthSessionScope {
        tenant_id,
        app_id,
        user_id,
        device_id: wire2::device_id_for_static_key(&wire2::keys::x25519_public(&private_key)),
        protocol_session_id: user_id,
        auth_session_id: Uuid::now_v7(),
    };
    let sender_key = [0x61; 32];
    let recipient_key = [0x62; 32];
    let sender_scope = make_scope(SENDER, sender_key);
    let recipient_scope = make_scope(RECIPIENT, recipient_key);
    let sender_token = issue_test_login(&refresh, &sender_scope).await;
    let recipient_token = issue_test_login(&refresh, &recipient_scope).await;
    let dir = tempfile::tempdir().unwrap();
    let recipient_path = dir.path().join("recipient.sqlite");
    let sender = connect_sdk(
        &address,
        pinned,
        &sender_scope,
        sender_key,
        sender_token,
        &dir.path().join("sender.sqlite"),
    )
    .await;
    let recipient = connect_sdk(
        &address,
        pinned,
        &recipient_scope,
        recipient_key,
        recipient_token.clone(),
        &recipient_path,
    )
    .await;
    let scope = recipient.rpc.envelope_sync_scope().unwrap();
    expect_device_presence(&fixture, &recipient_scope, "online").await;
    sender.api.trigger_updates_sync_once().await.unwrap();
    recipient.api.trigger_updates_sync_once().await.unwrap();
    let baseline = recipient
        .store
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(baseline.pts, initial_pts);

    let event = Arc::new(ReceivedMessage::default());
    recipient
        .api
        .register_update_listener(event.clone())
        .unwrap();
    let online_seq = send_text(&sender, 1001, "while connected").await;
    assert!(consumer.consume_once_async(32).await > 0);
    timeout(Duration::from_secs(5), event.0.notified())
        .await
        .expect("expected live SDK delivery");
    let online = recipient
        .store
        .get_messages_backward(1, SENDER, i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(online.len(), 1);
    assert_eq!(online[0].message_id, online_seq);
    assert_eq!(online[0].message_text.as_deref(), Some("while connected"));
    assert_eq!(
        recipient
            .store
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts,
        baseline.pts + 1
    );
    recipient.runtime.disconnect().await.unwrap();
    drop(recipient);
    expect_device_presence(&fixture, &recipient_scope, "offline").await;

    let offline_seq = send_text(&sender, 1002, "while disconnected").await;
    assert_eq!(offline_seq, online_seq + 1);
    assert!(consumer.consume_once_async(32).await > 0);
    let reopened = connect_sdk(
        &address,
        pinned,
        &recipient_scope,
        recipient_key,
        recipient_token,
        &recipient_path,
    )
    .await;
    assert_eq!(reopened.rpc.envelope_sync_scope(), Some(scope.clone()));
    expect_device_presence(&fixture, &recipient_scope, "online").await;
    assert!(!reopened
        .store
        .message_exists(1, SENDER, offline_seq)
        .await
        .unwrap());
    reopened.api.trigger_updates_sync_once().await.unwrap();
    reopened.api.trigger_updates_sync_once().await.unwrap();
    let messages = reopened
        .store
        .get_messages_backward(1, SENDER, i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|m| (m.message_id, m.message_text.as_deref()))
            .collect::<Vec<_>>(),
        [
            (offline_seq, Some("while disconnected")),
            (online_seq, Some("while connected")),
        ]
    );
    let dialog = reopened.store.get_dialog(1, SENDER).await.unwrap().unwrap();
    assert_eq!((dialog.top_message, dialog.unread_count), (offline_seq, 2));
    let after = reopened
        .store
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after.pts, after.seq, after.qts),
        (baseline.pts + 2, baseline.seq, baseline.qts)
    );
    reopened.runtime.disconnect().await.unwrap();
    sender.runtime.disconnect().await.unwrap();
}
