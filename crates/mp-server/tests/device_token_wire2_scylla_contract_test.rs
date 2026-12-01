//! Production Wire2 socket and native Scylla device-token, tenant and session repositories.
#![cfg(feature = "scylla-backend")]

#[path = "support/wire2_socket.rs"]
mod wire2_socket;

use awc::ws::{Frame, Message as WsMessage};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use im_protocol::protocol::{
    api_response, AccountRegisterDeviceRequest, AccountRegisterDeviceResponse,
    AccountUnregisterDeviceRequest, AccountUnregisterDeviceResponse, ApiMethodId, ApiRequest,
};
use im_protocol::server::InMemoryServerStorage;
use im_protocol::wire2::{
    self,
    control::{error_code, session_state, ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2},
    uk, ClientHandshakeConfig, Fields, SessionHandle, TransportKind, WireMessage,
};
use mp_server::messaging::{
    protocol_server::{ProtocolServer, ProtocolServerConfig},
    protocol_storage::SharedServerStorage,
    wire2_auth::Wire2EnvelopeHost,
};
use mp_server::repository::{
    scylla_impl::{
        self, ScyllaAuthRefreshSessionRepository, ScyllaAuthSessionOutboxRepository,
        ScyllaDeviceTokenEndpointRepository, ScyllaTenantAppMappingRepository,
        ScyllaTenantRepository,
    },
    AuthSessionOutboxRepository, AuthSessionScope, DatabaseManager, DeviceTokenEndpointOutboxKind,
    DeviceTokenEndpointOutboxStatus, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
    DeviceTokenOwnerRelation, NewTenantEntity, RegisterDeviceTokenEndpoint,
    TenantAppMappingRepository, TenantRepository,
};
use mp_server::services::{
    auth::AuthService,
    device_token_envelope::{DeviceTokenEnvelopeKeyError, DeviceTokenEnvelopeKeyProvider},
    AuthSessionOutboxDispatcher, DeviceTokenEndpointOutboxDispatcher,
};
use prost::Message;
use scylla::client::{session::Session, session_builder::SessionBuilder};
use std::fs;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;
use uuid::Uuid;
use wire2_socket::{
    issue_test_login, open_wire, read_binary, register_public_gateway, start_socket_server,
};

struct SealBarrier {
    verified: oneshot::Sender<()>,
    resume: mpsc::Receiver<()>,
}

#[derive(Default)]
struct FixtureKey(Mutex<Option<SealBarrier>>);

impl DeviceTokenEnvelopeKeyProvider for FixtureKey {
    /// Seals the acceptance fixture's endpoint at key version one.
    fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
        let barrier = self.0.lock().unwrap().take();
        if let Some(barrier) = barrier {
            barrier.verified.send(()).unwrap();
            barrier.resume.recv_timeout(Duration::from_secs(4)).unwrap();
        }
        Ok((1, [0x61; 32]))
    }

    /// Opens key version one for the idempotent Wire2 retry.
    fn resolve_key(&self, version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
        (version == 1)
            .then_some([0x61; 32])
            .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
    }
}

/// Prepares an isolated migrated keyspace because the outbox workers claim across tenants.
async fn scylla_session() -> (Arc<Session>, String) {
    let points = std::env::var("SCYLLA_CONTACT_POINTS").expect("requires SCYLLA_CONTACT_POINTS");
    let session = SessionBuilder::new()
        .known_nodes(&points.split(',').collect::<Vec<_>>())
        .build()
        .await
        .expect("connect to disposable Scylla server");
    let keyspace = format!("wire2_push_{}", Uuid::new_v4().simple());
    session
        .query_unpaged(
            format!("CREATE KEYSPACE {keyspace} WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"),
            (),
        )
        .await
        .expect("create isolated Wire2 device-token keyspace");
    session.use_keyspace(&keyspace, true).await.unwrap();

    let mut migrations = fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/scylla/migrations"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join("up.scylla.cql"))
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();
    migrations.sort();
    for migration in migrations {
        let source = fs::read_to_string(&migration).unwrap();
        let statements = source
            .lines()
            .filter(|line| !line.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        for statement in statements
            .split(';')
            .map(str::trim)
            .filter(|sql| !sql.is_empty())
        {
            session
                .query_unpaged(statement, ())
                .await
                .unwrap_or_else(|error| panic!("apply {}: {error}", migration.display()));
        }
    }
    (Arc::new(session), keyspace)
}

/// Exchanges one encrypted request and checks the correlation on the sealed reply.
async fn call<S, E>(socket: &mut S, channel: &SessionHandle, request: ApiRequest) -> WireMessage
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    let request_id = request.request_id as u64;
    let method_id = request.method_id as u32;
    for frame in channel
        .seal(&uk::request_message(request_id, &request, 10_000))
        .unwrap()
    {
        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
    }
    loop {
        let opened = channel.open(&read_binary(socket).await).unwrap();
        for frame in opened.outbound {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        for reply in opened.messages {
            match reply.fields {
                Fields::Response {
                    request_id: id,
                    method_id: method,
                    ..
                }
                | Fields::Error {
                    request_id: id,
                    method_id: method,
                } => {
                    assert_eq!((id, method), (request_id, method_id));
                    return reply;
                }
                _ => panic!("unexpected Wire2 message {reply:?}"),
            }
        }
    }
}

/// Close a WebSocket while the server reactor can still detach its Wire2 session.
async fn close_socket<S, E>(socket: &mut S)
where
    S: Sink<WsMessage> + Stream<Item = Result<Frame, E>> + Unpin,
    S::Error: std::fmt::Debug,
    E: std::fmt::Debug,
{
    socket.send(WsMessage::Close(None)).await.unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(4), socket.next())
        .await
        .expect("server must complete WebSocket shutdown");
    assert!(
        matches!(frame, None | Some(Ok(Frame::Close(_)))),
        "unexpected post-close frame {frame:?}"
    );
}

/// Decodes a successful typed device-token RPC reply.
fn payload<T: Message + Default>(reply: &WireMessage) -> T {
    let response = uk::decode_response(reply).unwrap();
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("expected a successful device-token response: {response:?}");
    };
    T::decode(bytes.as_slice()).unwrap()
}

/// Verifies active same-device proof and registration/removal through a live encrypted socket.
#[actix_rt::test]
async fn should_verify_scylla_device_tokens_over_wire2() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_test_writer()
        .init();
    let (session, keyspace) = scylla_session().await;
    scylla_impl::init_schema(&session).await.unwrap();
    let tenant_id = Uuid::new_v4();
    let app_id = (tenant_id.as_u128() % 1_000_000_000_000_000) as i64 + 100;
    ScyllaTenantRepository::new(session.clone())
        .create(NewTenantEntity {
            id: tenant_id,
            name: "Wire2 device token".into(),
            domain: format!("device-token-{tenant_id}.example"),
            config: None,
            status: Some("active".into()),
        })
        .await
        .unwrap();
    ScyllaTenantAppMappingRepository::new(session.clone())
        .upsert(tenant_id, app_id, None)
        .await
        .unwrap();

    let refresh = Arc::new(ScyllaAuthRefreshSessionRepository::new(session.clone()));
    let endpoints = Arc::new(ScyllaDeviceTokenEndpointRepository::new(session.clone()));
    let outbox = Arc::new(ScyllaAuthSessionOutboxRepository::new(session.clone()));
    let app_ref = "app_wire2_device_token";
    let mut protocol = ProtocolServer::new_with_storage(
        ProtocolServerConfig {
            wire2_envelope_hosts: vec![Wire2EnvelopeHost {
                app_ref: app_ref.into(),
                app_id,
                tenant_id,
            }],
            ..Default::default()
        },
        Arc::new(SharedServerStorage::new(Arc::new(
            InMemoryServerStorage::new(),
        ))),
    )
    .await
    .unwrap();
    let auth = Arc::new(
        AuthService::new()
            .with_refresh_session_repository(refresh.clone())
            .with_auth_session_outbox_repository(outbox.clone())
            .with_device_token_endpoint_cleanup(endpoints.clone()),
    );
    let key_provider = Arc::new(FixtureKey::default());
    protocol.set_device_token_key_provider(key_provider.clone());
    register_public_gateway(
        &mut protocol,
        Arc::new(DatabaseManager::with_scylla_session(session.clone())),
    )
    .await;
    let pinned = protocol
        .message_server()
        .read()
        .await
        .key_manager()
        .pinned_key()
        .unwrap();
    let updates = Arc::clone(protocol.updates_manager());
    let listener = start_socket_server(Arc::new(protocol)).await;
    let private = [0x52; 32];
    let device_id = wire2::device_id_for_static_key(&wire2::keys::x25519_public(&private));
    let config = ClientHandshakeConfig {
        server_key: pinned,
        app_ref: app_ref.into(),
        client_build: "scylla-wire2-device-token".into(),
        transport: TransportKind::Wss,
        client_static_private: private,
        offer: ClientOffer {
            capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
            ..Default::default()
        },
        rekey: Default::default(),
    };
    let caller = AuthSessionScope {
        tenant_id,
        app_id,
        user_id: 101,
        device_id,
        protocol_session_id: 201,
        auth_session_id: Uuid::new_v4(),
    };
    let sibling = AuthSessionScope {
        user_id: 102,
        protocol_session_id: 202,
        auth_session_id: Uuid::new_v4(),
        ..caller.clone()
    };
    let owner = |scope: &AuthSessionScope| DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id,
        owner: DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id,
        },
    };
    let register = |id, token: &str, other_uids| ApiRequest {
        request_id: id,
        method_id: ApiMethodId::ApiAccountRegisterdevice as i32,
        app_id,
        params: AccountRegisterDeviceRequest {
            token_type: 2,
            token: token.into(),
            other_uids,
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let unregister = |id, other_uids, expected_version| ApiRequest {
        request_id: id,
        method_id: ApiMethodId::ApiAccountUnregisterdevice as i32,
        app_id,
        params: AccountUnregisterDeviceRequest {
            token_type: 2,
            token: "second-scylla-wire2-token".into(),
            other_uids,
            expected_version,
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let register_host = |request_id, token: &str| ApiRequest {
        request_id,
        method_id: ApiMethodId::ApiAccountRegisterdevice as i32,
        app_id,
        params: AccountRegisterDeviceRequest {
            token_type: 2,
            token: token.into(),
            use_verified_device_owners: true,
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let unregister_host = |request_id| ApiRequest {
        request_id,
        method_id: ApiMethodId::ApiAccountUnregisterdevice as i32,
        app_id,
        params: AccountUnregisterDeviceRequest {
            unregister_current_device: true,
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };

    let (_, mut guest) = awc::Client::new()
        .ws(listener.url("/ws"))
        .connect()
        .await
        .unwrap();
    let (state, anonymous) = open_wire(&mut guest, config.clone(), ClientAuth::default()).await;
    assert_eq!(state, session_state::PENDING_AUTH);
    let first_token = "first-scylla-wire2-token";
    for request in [
        register(1, first_token, vec![]),
        unregister(2, vec![sibling.user_id], None),
        register_host(3, first_token),
        unregister_host(4),
    ] {
        let rejected = call(&mut guest, &anonymous, request).await;
        assert!(matches!(rejected.fields, Fields::Error { .. }));
        let status = uk::decode_status(&rejected).unwrap();
        assert_eq!(
            (status.code, status.safe_message.as_str()),
            (error_code::AUTH_REQUIRED, "REQ_AUTH_REQUIRED")
        );
    }
    assert!(endpoints
        .list_for_owner(&owner(&caller))
        .await
        .unwrap()
        .is_empty());
    close_socket(&mut guest).await;

    let (_, mut socket) = awc::Client::new()
        .ws(listener.url("/ws"))
        .connect()
        .await
        .unwrap();
    let access_token = issue_test_login(refresh.as_ref(), &caller).await;
    let (state, channel) = open_wire(
        &mut socket,
        config.clone(),
        ClientAuth {
            access_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(state, session_state::AUTHENTICATED);
    assert!(channel.has_capability(MESSAGE_ENVELOPE_V2));
    let first: AccountRegisterDeviceResponse =
        payload(&call(&mut socket, &channel, register(1, first_token, vec![])).await);
    assert!(first.result);
    let retry: AccountRegisterDeviceResponse =
        payload(&call(&mut socket, &channel, register(2, first_token, vec![])).await);
    assert_eq!(retry, first);
    let old = endpoints
        .list_for_owner(&owner(&caller))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(first.endpoint_version, Some(old.version));
    assert_eq!(old.token_key_version, 1);
    assert!(!old
        .encrypted_token
        .windows(first_token.len())
        .any(|window| window == first_token.as_bytes()));

    let sibling_token = issue_test_login(refresh.as_ref(), &sibling).await;
    let foreign = AuthSessionScope {
        app_id: app_id + 1,
        user_id: 103,
        protocol_session_id: 203,
        auth_session_id: Uuid::new_v4(),
        ..caller.clone()
    };
    issue_test_login(refresh.as_ref(), &foreign).await;
    // The admin listing index is independent of the device authorization projection.
    session
        .query_unpaged(
            "DELETE FROM auth_refresh_sessions_all WHERE bucket = ? AND token_hash = ?",
            (0_i8, sibling.auth_session_id.simple().to_string()),
        )
        .await
        .unwrap();
    let new_token = "second-scylla-wire2-token";
    let denied = call(
        &mut socket,
        &channel,
        register(3, new_token, vec![foreign.user_id]),
    )
    .await;
    assert!(matches!(uk::decode_response(&denied).unwrap().result,
        Some(api_response::Result::Error(error)) if error.code == 403 && error.message.contains("DEVICE_TOKEN_OWNER_PROOF_INVALID")));
    assert_eq!(endpoints.find(&old.key).await.unwrap(), Some(old.clone()));
    let joined: AccountRegisterDeviceResponse =
        payload(&call(&mut socket, &channel, register_host(4, first_token)).await);
    let updated = endpoints.find(&old.key).await.unwrap().unwrap();
    assert_eq!(joined.endpoint_version, Some(updated.version));
    assert!(updated.version > old.version);
    assert_eq!(
        updated.owner_snapshot,
        [owner(&caller).owner, owner(&sibling).owner].into()
    );
    assert!(endpoints
        .list_for_owner(&owner(&foreign))
        .await
        .unwrap()
        .is_empty());

    let rotated: AccountRegisterDeviceResponse = payload(
        &call(
            &mut socket,
            &channel,
            register(5, new_token, vec![sibling.user_id]),
        )
        .await,
    );
    let current = endpoints.list_for_owner(&owner(&caller)).await.unwrap();
    let [current] = current.as_slice() else {
        panic!("one current Scylla endpoint");
    };
    assert_eq!(rotated.endpoint_version, Some(current.version));
    assert_eq!(
        current.owner_snapshot,
        [owner(&caller).owner, owner(&sibling).owner].into()
    );
    assert!(endpoints.find(&old.key).await.unwrap().is_none());
    assert_eq!(
        endpoints
            .list_outbox(&old.key)
            .await
            .unwrap()
            .last()
            .unwrap()
            .kind,
        DeviceTokenEndpointOutboxKind::EndpointRemoved
    );

    let removed: AccountUnregisterDeviceResponse = payload(
        &call(
            &mut socket,
            &channel,
            unregister(6, vec![sibling.user_id], rotated.endpoint_version),
        )
        .await,
    );
    assert!(removed.result);
    assert!(endpoints
        .list_for_owner(&owner(&caller))
        .await
        .unwrap()
        .is_empty());
    let remaining = endpoints.find(&current.key).await.unwrap().unwrap();
    assert_eq!(remaining.owner_snapshot, [owner(&sibling).owner].into());

    let extra: AccountRegisterDeviceResponse = payload(
        &call(
            &mut socket,
            &channel,
            ApiRequest {
                request_id: 7,
                method_id: ApiMethodId::ApiAccountRegisterdevice as i32,
                app_id,
                params: AccountRegisterDeviceRequest {
                    token_type: 1,
                    app_sandbox: true,
                    token: "scylla-shared-sandbox".into(),
                    use_verified_device_owners: true,
                    ..Default::default()
                }
                .encode_to_vec(),
                ..Default::default()
            },
        )
        .await,
    );
    assert!(extra.result);
    let sandbox = endpoints
        .list_for_owner(&owner(&caller))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(extra.endpoint_version, Some(sandbox.version));

    let (_, mut sibling_socket) = awc::Client::new()
        .ws(listener.url("/ws"))
        .connect()
        .await
        .unwrap();
    let (state, sibling_channel) = open_wire(
        &mut sibling_socket,
        config,
        ClientAuth {
            access_token: sibling_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(state, session_state::AUTHENTICATED);
    let (verified, verification) = oneshot::channel();
    let (resume, wait_to_resume) = mpsc::channel();
    *key_provider.0.lock().unwrap() = Some(SealBarrier {
        verified,
        resume: wait_to_resume,
    });
    let (response, ()) = tokio::join!(
        call(
            &mut sibling_socket,
            &sibling_channel,
            register_host(1, "scylla-rotation-after-owner-revocation"),
        ),
        async {
            tokio::time::timeout(Duration::from_secs(3), verification)
                .await
                .expect("the rotation captured the owner proof before sealing")
                .unwrap();
            assert!(auth.logout_current_session(&caller).await.unwrap());
            let still_shared = endpoints.find(&sandbox.key).await.unwrap().unwrap();
            assert_eq!(still_shared.owner_snapshot, [owner(&sibling).owner].into());
            assert!(still_shared.version > sandbox.version);
            resume.send(()).unwrap();
        },
    );
    let response: AccountRegisterDeviceResponse = payload(&response);
    let rotated_rows: Vec<_> = endpoints
        .list_for_owner(&owner(&sibling))
        .await
        .unwrap()
        .into_iter()
        .filter(|endpoint| endpoint.key.token_type == 2)
        .collect();
    let [after_revocation] = rotated_rows.as_slice() else {
        panic!("one current endpoint after racing rotation");
    };
    assert_eq!(response.endpoint_version, Some(after_revocation.version));
    assert_eq!(
        after_revocation.owner_snapshot,
        [owner(&sibling).owner].into()
    );
    assert!(endpoints.find(&remaining.key).await.unwrap().is_none());
    assert!(endpoints
        .list_for_owner(&owner(&caller))
        .await
        .unwrap()
        .is_empty());

    let denied = call(
        &mut socket,
        &channel,
        register(8, new_token, vec![sibling.user_id]),
    )
    .await;
    assert!(matches!(uk::decode_response(&denied).unwrap().result,
        Some(api_response::Result::Error(error)) if error.message.contains("authorization session inactive")));
    let denied = call(&mut socket, &channel, unregister_host(9)).await;
    assert!(matches!(uk::decode_response(&denied).unwrap().result,
        Some(api_response::Result::Error(error)) if error.message.contains("authorization session inactive")));
    assert_eq!(
        endpoints
            .find(&after_revocation.key)
            .await
            .unwrap()
            .as_ref(),
        Some(after_revocation)
    );

    close_socket(&mut socket).await;
    let last: AccountUnregisterDeviceResponse =
        payload(&call(&mut sibling_socket, &sibling_channel, unregister_host(2)).await);
    assert!(last.result);
    assert!(endpoints
        .find(&after_revocation.key)
        .await
        .unwrap()
        .is_none());
    assert!(endpoints.find(&sandbox.key).await.unwrap().is_none());

    let registered: AccountRegisterDeviceResponse = payload(
        &call(
            &mut sibling_socket,
            &sibling_channel,
            register_host(3, "scylla-deferred-cleanup"),
        )
        .await,
    );
    assert!(registered.result);
    let replacement = AuthSessionScope {
        protocol_session_id: sibling.protocol_session_id + 1,
        auth_session_id: Uuid::now_v7(),
        ..sibling
    };
    issue_test_login(refresh.as_ref(), &replacement).await;
    assert!(outbox
        .revoke_current_session_with_outbox(&sibling, "self_logout")
        .await
        .unwrap());
    let dispatcher = AuthSessionOutboxDispatcher::new(outbox.clone(), updates)
        .with_device_token_logout_cleanup(endpoints.clone(), refresh.clone());
    let now = chrono::Utc::now() + chrono::Duration::seconds(1);
    assert_eq!(dispatcher.dispatch_due(now, 8).await.unwrap(), 4);
    let scope = owner(&replacement);
    let retained = endpoints.list_for_owner(&scope).await.unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(registered.endpoint_version, Some(retained[0].version));
    assert!(outbox
        .revoke_current_session_with_outbox(&replacement, "self_logout")
        .await
        .unwrap());
    let after_revocation = chrono::Utc::now() + chrono::Duration::seconds(1);
    assert_eq!(
        dispatcher.dispatch_due(after_revocation, 8).await.unwrap(),
        2
    );
    assert!(endpoints.list_for_owner(&scope).await.unwrap().is_empty());

    let local_recovery = DeviceTokenEndpointOutboxDispatcher::new_for_registration_recovery(
        endpoints.clone(),
        refresh.clone(),
        Ok(None),
    );
    local_recovery
        .dispatch_due(chrono::Utc::now() + chrono::Duration::seconds(1), 64)
        .await
        .unwrap();
    let new_login = AuthSessionScope {
        protocol_session_id: caller.protocol_session_id + 10,
        auth_session_id: Uuid::now_v7(),
        ..caller
    };
    issue_test_login(refresh.as_ref(), &new_login).await;
    let [before_revocation] = retained.as_slice() else {
        panic!("one registered endpoint before the simulated interruption");
    };
    let stale = endpoints
        .register_for_device(RegisterDeviceTokenEndpoint {
            key: before_revocation.key.clone(),
            encrypted_token: before_revocation.encrypted_token.clone(),
            token_key_version: before_revocation.token_key_version,
            encrypted_secret: before_revocation.encrypted_secret.clone(),
            secret_key_version: before_revocation.secret_key_version,
            no_muted: before_revocation.no_muted,
            caller: owner(&new_login).owner,
            owner_snapshot: [owner(&new_login).owner, scope.owner].into(),
            expected_version: None,
        })
        .await
        .unwrap();
    let without_broker = DeviceTokenEndpointOutboxDispatcher::new_for_registration_recovery(
        endpoints.clone(),
        refresh.clone(),
        Err("fixture broker unavailable".into()),
    );
    let now = chrono::Utc::now() + chrono::Duration::seconds(1);
    assert_eq!(without_broker.dispatch_due(now, 8).await.unwrap(), 0);
    let recovered = endpoints.find(&stale.key).await.unwrap().unwrap();
    assert_eq!(recovered.owner_snapshot, [owner(&new_login).owner].into());
    assert!(endpoints.list_for_owner(&scope).await.unwrap().is_empty());
    let pending = endpoints.list_outbox(&stale.key).await.unwrap();
    assert!(pending.iter().any(|event| event.version == stale.version
        && event.status == DeviceTokenEndpointOutboxStatus::Pending
        && event.retry_count == 1));
    assert!(
        local_recovery
            .dispatch_due(now + chrono::Duration::seconds(6), 8)
            .await
            .unwrap()
            >= 1
    );
    assert_eq!(endpoints.find(&stale.key).await.unwrap(), Some(recovered));

    close_socket(&mut sibling_socket).await;
    listener.stop().await;
    session
        .query_unpaged(format!("DROP KEYSPACE {keyspace}"), ())
        .await
        .expect("drop the Wire2 device-token fixture keyspace");
}
