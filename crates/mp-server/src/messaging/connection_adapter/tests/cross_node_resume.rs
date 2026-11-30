//! Cross-node WebSocket resume using separate protocol instances and a restricted PostgreSQL role.

use super::envelope_activity::{create_activity_app, ImAppRole};
use super::*;
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager as DieselConnectionManager, Pool};
use diesel::sql_types::{Binary, Bool, Uuid as SqlUuid};
use diesel::{Connection as _, PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::{ApiInvokeModeValue, SyncState, UpdatesGetStateResponse, UpdatesState};
use im_protocol::wire2::{
    control::MESSAGE_ENVELOPE_V2, session::DefaultAcceptPolicy, ClientEndpoint,
};

use sha2::{Digest, Sha256};

#[derive(QueryableByName)]
struct ResumeExists {
    #[diesel(sql_type = Bool)]
    found: bool,
}

/// Checks durable visibility from a separate test connection without extending the application role.
fn has_resume(conn: &mut PgConnection, token: &[u8]) -> bool {
    diesel::sql_query(
        "SELECT EXISTS (SELECT 1 FROM ab_im.wire2_resume_sessions WHERE token_hash = $1) AS found",
    )
    .bind::<Binary, _>(Sha256::digest(token).as_slice())
    .get_result::<ResumeExists>(conn)
    .unwrap()
    .found
}

/// Waits for the source node's asynchronous detach transaction to commit.
async fn wait_for_detach(conn: &mut PgConnection, token: &[u8]) {
    timeout(Duration::from_secs(3), async {
        while !has_resume(conn, token) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the old node must persist its detached state");
}

struct ResumeProbe(ApiMethodId);

impl im_protocol::server::RpcHandler for ResumeProbe {
    /// Enables live pushes through the production sync gate before returning a fixed position.
    fn handle(
        &self,
        context: &im_protocol::RpcContext,
        _params: &[u8],
    ) -> im_protocol::ProtocolResult<Vec<u8>> {
        if self.0 == ApiMethodId::ApiUpdatesGetstate {
            context.open_envelope_sync_gate()?;
            return Ok(UpdatesGetStateResponse {
                result: Some(UpdatesState::default()),
                sync_state: Some(SyncState {
                    qts: 17,
                    ..Default::default()
                }),
            }
            .encode_to_vec());
        }
        Ok(vec![1])
    }

    /// Identifies the RPC used to select the main or media role.
    fn method_id(&self) -> i32 {
        self.0 as i32
    }

    /// Bounds the fixture handler.
    fn timeout(&self) -> Duration {
        Duration::from_secs(3)
    }
}

/// Starts an independent adapter runtime sharing only the database with its peer.
async fn start_resume_node(
    url: &str,
    auth: Arc<AuthService>,
) -> (
    actix_test::TestServer,
    Arc<ProtocolServer>,
    Arc<ConnectionManager>,
) {
    let pool = Pool::builder()
        .max_size(3)
        .connection_customizer(Box::new(ImAppRole))
        .build(DieselConnectionManager::new(url))
        .unwrap();
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut server = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
        .await
        .unwrap();
    server.set_device_profile_pool(pool);
    server.set_auth_service(auth);
    {
        let mut message = server.message_server().write().await;
        message
            .key_manager()
            .set_accept_policy(Arc::new(DefaultAcceptPolicy {
                capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
                ..Default::default()
            }));
        for method in [
            ApiMethodId::ApiUpdatesGetstate,
            ApiMethodId::ApiFileGetFsConfig,
        ] {
            message
                .rpc_server_mut()
                .register_handler(Box::new(ResumeProbe(method)));
        }
    }
    let server = Arc::new(server);
    let manager = Arc::new(ConnectionManager::new());
    let deps = TestWsRouteDeps {
        protocol_server: Arc::clone(&server),
        connection_manager: Arc::clone(&manager),
        message_auth_service: build_test_message_auth_service_for_ws().await,
        connection_config: ConnectionAdapterConfig::default(),
        force_stale_on_start: false,
    };
    let srv = actix_test::start(move || {
        App::new()
            .app_data(web::Data::new(deps.clone()))
            .route("/ws", web::get().to(test_ws_route))
    });
    (srv, server, manager)
}

/// Reports whether the verified login has a session row before its first sync.
fn has_unstarted_sync_session(conn: &mut PgConnection, scope: &AuthSessionScope) -> bool {
    diesel::sql_query(
        "SELECT EXISTS (SELECT 1 FROM ab_im.im_sync_sessions
         WHERE tenant_id = $1 AND auth_session_id = $2 AND first_state_at IS NULL) AS found",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.auth_session_id)
    .get_result::<ResumeExists>(conn)
    .unwrap()
    .found
}

/// Repairs a failed initial activity write when the pending authorization resumes on another node.
#[actix_rt::test]
async fn should_restore_missing_sync_activity_when_a_pending_connection_resumes() {
    let _guard = connection_adapter_test_lock();
    let _jwt_secret = EnvVarGuard::set("JWT_SECRET", Some("default-secret"));
    let url = crate::test_support::database_url("pending Wire2 resume activity");
    let mut observer = PgConnection::establish(&url).unwrap();
    let (tenant_id, app_id) = create_activity_app(&mut observer);
    let scope = AuthSessionScope {
        tenant_id,
        app_id,
        user_id: 9755,
        device_id: ws_test_device_id(),
        protocol_session_id: 9855,
        auth_session_id: Uuid::new_v4(),
    };
    let constraint = format!("reject_activity_{}", scope.auth_session_id.simple());
    observer
        .batch_execute(&format!(
            "ALTER TABLE ab_im.im_sync_sessions ADD CONSTRAINT {constraint}
             CHECK (auth_session_id <> '{}') NOT VALID",
            scope.auth_session_id
        ))
        .unwrap();
    let auth = Arc::new(AuthService::new().with_refresh_session_repository(Arc::new(
        ExactScopeRefreshSessionRepository {
            active_scope: scope.clone(),
        },
    )));
    let access_token = auth.generate_access_token(&scope).unwrap();
    let (origin, _, origin_manager) = start_resume_node(&url, Arc::clone(&auth)).await;
    let (target, _, target_manager) = start_resume_node(&url, auth).await;
    let mut config = wire2_compat::client_config(TEST_CLIENT_STATIC_KEY);
    config.offer.capabilities = vec![MESSAGE_ENVELOPE_V2.to_owned()];

    let (_, mut socket) = awc::Client::new()
        .ws(origin.url("/ws"))
        .connect()
        .await
        .unwrap();
    let client = ClientEndpoint::connect(config.clone(), token_auth(access_token)).unwrap();
    let (_, states) = drive_wire2_handshake(&mut socket, client).await;
    assert_eq!(states.last().unwrap().0, session_state::AUTHENTICATED);
    timeout(Duration::from_secs(3), async {
        while origin_manager
            .connection_ids_for_user(scope.user_id)
            .is_empty()
        {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the source must finish binding despite the rejected activity write");
    assert!(!has_unstarted_sync_session(&mut observer, &scope));
    observer
        .batch_execute(&format!(
            "ALTER TABLE ab_im.im_sync_sessions DROP CONSTRAINT {constraint}"
        ))
        .unwrap();

    let resume_token = states.last().unwrap().1.resume_token.clone();
    socket.send(WsMessage::Close(None)).await.unwrap();
    drop(socket);
    wait_for_detach(&mut observer, &resume_token).await;

    let (_, mut socket) = awc::Client::new()
        .ws(target.url("/ws"))
        .connect()
        .await
        .unwrap();
    let client = ClientEndpoint::connect(
        config,
        ClientAuth {
            resume_token,
            ..Default::default()
        },
    )
    .unwrap();
    let (_, states) = drive_wire2_handshake(&mut socket, client).await;
    assert_eq!(states.last().unwrap().0, session_state::RESUMED);
    let connection_id = timeout(Duration::from_secs(3), async {
        loop {
            if let Some(id) = target_manager.connection_ids_for_user(scope.user_id).pop() {
                break id;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the target must finish binding the restored connection");
    assert_eq!(
        target_manager.connection_role(&connection_id),
        Some(ConnectionRole::Pending)
    );
    assert!(
        has_unstarted_sync_session(&mut observer, &scope),
        "the restored login must repair its activity before the first sync RPC"
    );
    socket.send(WsMessage::Close(None)).await.unwrap();
}

/// Resumes both connection roles from another node and verifies atomic single use under concurrent redemption.
#[actix_rt::test]
async fn should_resume_on_another_node_once_with_the_verified_role_and_push_state() {
    let _guard = connection_adapter_test_lock();
    let _jwt_secret = EnvVarGuard::set("JWT_SECRET", Some("default-secret"));
    let url = crate::test_support::database_url("cross-node wire2 resume");
    let mut observer = PgConnection::establish(&url).unwrap();
    let (tenant_id, app_id) = create_activity_app(&mut observer);
    let scope = AuthSessionScope {
        tenant_id,
        app_id,
        user_id: 9754,
        device_id: ws_test_device_id(),
        protocol_session_id: 9854,
        auth_session_id: Uuid::new_v4(),
    };
    let auth = Arc::new(AuthService::new().with_refresh_session_repository(Arc::new(
        ExactScopeRefreshSessionRepository {
            active_scope: scope.clone(),
        },
    )));
    let access_token = auth.generate_access_token(&scope).unwrap();
    let (origin, origin_server, origin_manager) = start_resume_node(&url, Arc::clone(&auth)).await;
    let (target, target_server, target_manager) = start_resume_node(&url, auth).await;
    let mut config = wire2_compat::client_config(TEST_CLIENT_STATIC_KEY);
    config.offer.capabilities = vec![MESSAGE_ENVELOPE_V2.to_owned()];
    let connect = |url: String, config, auth| async move {
        let (_, mut framed) = awc::Client::new().ws(url).connect().await.unwrap();
        let client = ClientEndpoint::connect(config, auth).unwrap();
        let (session, states) = drive_wire2_handshake(&mut framed, client).await;
        (framed, session, states)
    };
    let origin_bridge =
        ConnectionManagerPushBridge::new(Arc::clone(origin_server.message_server()));
    let target_bridge =
        ConnectionManagerPushBridge::new(Arc::clone(target_server.message_server()));
    let mut push = service_notification_push(scope.user_id, scope.device_id);
    push.app_id = app_id;
    push.update_message.as_mut().unwrap().app_id = app_id;
    for (method, role) in [
        (ApiMethodId::ApiUpdatesGetstate, ConnectionRole::Normal),
        (
            ApiMethodId::ApiFileGetFsConfig,
            ConnectionRole::FileTransferOnly,
        ),
    ] {
        let main = role == ConnectionRole::Normal;
        let (mut socket, session, states) = connect(
            origin.url("/ws"),
            config.clone(),
            token_auth(access_token.clone()),
        )
        .await;
        assert_eq!(states.last().unwrap().0, session_state::AUTHENTICATED);
        let token = states.last().unwrap().1.resume_token.clone();
        let request = ApiRequest {
            request_id: 1,
            app_id,
            method_id: method as i32,
            invoke_mode: if main {
                0
            } else {
                ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32
            },
            ..Default::default()
        };
        let frame = session
            .seal(&uk::request_message(1, &request, 10_000))
            .unwrap()
            .remove(0);
        framed_send_binary(&mut socket, frame, "select role before crossing nodes").await;
        let reply = collect_wire2_until(&mut socket, &session, |messages| {
            messages
                .iter()
                .any(|message| matches!(message.fields, Fields::Response { request_id: 1, .. }))
        })
        .await;
        assert!(
            reply
                .iter()
                .find_map(|message| uk::decode_response(message).ok())
                .unwrap()
                .success
        );
        if main {
            origin_bridge.deliver_push(&push).unwrap();
            collect_wire2_until(&mut socket, &session, |messages| {
                messages
                    .iter()
                    .any(|message| matches!(message.fields, Fields::Push { push_seq: 1, .. }))
            })
            .await;
        }
        socket.send(WsMessage::Close(None)).await.unwrap();
        drop(socket);
        timeout(Duration::from_secs(3), async {
            while origin_manager.get_connection_count().await != 0 {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        wait_for_detach(&mut observer, &token).await;

        let resume = ClientAuth {
            resume_token: token.clone(),
            ..Default::default()
        };
        if main {
            let mut wrong_app = config.clone();
            wrong_app.app_ref.push_str("_other");
            let mut wrong_device = config.clone();
            wrong_device.client_static_private = [0x71; 32];
            for invalid in [wrong_app, wrong_device] {
                let (_, _, states) = connect(target.url("/ws"), invalid, resume.clone()).await;
                assert_eq!(states.first().unwrap().0, session_state::RESUME_REJECTED);
                assert_eq!(states.last().unwrap().0, session_state::PENDING_AUTH);
                assert!(has_resume(&mut observer, &token));
            }
        }
        let (first, second) = tokio::join!(
            connect(target.url("/ws"), config.clone(), resume.clone()),
            connect(target.url("/ws"), config.clone(), resume),
        );
        let (mut winner, runner_up) = if first.2.last().unwrap().0 == session_state::RESUMED {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(
            winner.2.last().unwrap().0,
            session_state::RESUMED,
            "another node must redeem the detached token"
        );
        assert_eq!(
            runner_up.2.first().unwrap().0,
            session_state::RESUME_REJECTED
        );
        assert_eq!(runner_up.2.last().unwrap().0, session_state::PENDING_AUTH);
        assert!(!has_resume(&mut observer, &token));
        assert_ne!(winner.2.last().unwrap().1.resume_token, token);
        let id = timeout(Duration::from_secs(3), async {
            loop {
                if let Some(id) = target_manager
                    .connection_ids_for_user(scope.user_id)
                    .into_iter()
                    .next()
                {
                    break id;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(target_manager.connection_role(&id), Some(role));
        let context = target_server
            .message_server()
            .read()
            .await
            .online_registry()
            .get_connection_context(&id)
            .unwrap();
        assert_eq!(context.accepts_updates(), main);
        assert_eq!(context.delivered_inbox_qts(), None);
        if main {
            collect_wire2_until(&mut winner.0, &winner.1, |messages| {
                messages
                    .iter()
                    .any(|message| matches!(message.fields, Fields::Push { push_seq: 1, .. }))
            })
            .await;
            target_bridge.deliver_push(&push).unwrap();
            collect_wire2_until(&mut winner.0, &winner.1, |messages| {
                messages
                    .iter()
                    .any(|message| matches!(message.fields, Fields::Push { push_seq: 2, .. }))
            })
            .await;
        }
        let renewed = winner.2.last().unwrap().1.resume_token.clone();
        winner.0.send(WsMessage::Close(None)).await.unwrap();
        drop(winner);
        drop(runner_up);
        timeout(Duration::from_secs(3), async {
            while target_manager.get_connection_count().await != 0 {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if !main {
            wait_for_detach(&mut observer, &renewed).await;
            assert_eq!(
                diesel::sql_query(
                    "UPDATE ab_im.wire2_resume_sessions SET expires_at = clock_timestamp()
                     WHERE token_hash = $1",
                )
                .bind::<Binary, _>(Sha256::digest(&renewed).as_slice())
                .execute(&mut observer)
                .unwrap(),
                1
            );
            let (_, _, expired) = connect(
                origin.url("/ws"),
                config.clone(),
                ClientAuth {
                    resume_token: renewed.clone(),
                    ..Default::default()
                },
            )
            .await;
            assert_eq!(expired[0].0, session_state::RESUME_REJECTED);
            assert_eq!(
                expired[0].1.reason.as_ref().unwrap().safe_message,
                "RESUME_TOKEN_EXPIRED"
            );
            assert_eq!(expired.last().unwrap().0, session_state::PENDING_AUTH);
            assert!(!has_resume(&mut observer, &renewed));
        }
    }
}

/// Proves the production WebSocket response opens the held job and repeated sync keeps its identity.
#[actix_rt::test]
async fn should_release_device_ready_after_the_wire2_sync_response() {
    use crate::messaging::{
        update_state::UpdateStateManager, updates_handlers::UpdatesGetStateHandler,
    };
    use crate::updates::manager::UpdatesManager;
    use diesel::sql_types::Uuid as SqlUuid;

    #[derive(QueryableByName)]
    struct ReadyJob {
        #[diesel(sql_type = SqlUuid)]
        id: Uuid,
        #[diesel(sql_type = Bool)]
        released: bool,
    }

    let _guard = connection_adapter_test_lock();
    let _jwt_secret = EnvVarGuard::set("JWT_SECRET", Some("default-secret"));
    let url = crate::test_support::database_url("Wire2 DeviceReady response");
    let mut observer = PgConnection::establish(&url).unwrap();
    let (tenant_id, app_id) = create_activity_app(&mut observer);
    let scope = AuthSessionScope {
        tenant_id,
        app_id,
        user_id: 9755,
        device_id: ws_test_device_id(),
        protocol_session_id: 9855,
        auth_session_id: Uuid::new_v4(),
    };
    let auth = Arc::new(AuthService::new().with_refresh_session_repository(Arc::new(
        ExactScopeRefreshSessionRepository {
            active_scope: scope.clone(),
        },
    )));
    let token = auth.generate_access_token(&scope).unwrap();
    let (srv, server, _) = start_resume_node(&url, auth).await;
    let pool = Pool::builder()
        .max_size(2)
        .connection_customizer(Box::new(ImAppRole))
        .build(DieselConnectionManager::new(url))
        .unwrap();
    let manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    server
        .message_server()
        .write()
        .await
        .rpc_server_mut()
        .register_handler(Box::new(
            UpdatesGetStateHandler::new(manager).with_envelope_pool(pool),
        ));
    let mut config = wire2_compat::client_config(TEST_CLIENT_STATIC_KEY);
    config.offer.capabilities = vec![MESSAGE_ENVELOPE_V2.to_owned()];
    let (_, mut socket) = awc::Client::new()
        .ws(srv.url("/ws"))
        .connect()
        .await
        .unwrap();
    let client = ClientEndpoint::connect(config, token_auth(token)).unwrap();
    let (session, states) = drive_wire2_handshake(&mut socket, client).await;
    assert_eq!(states.last().unwrap().0, session_state::AUTHENTICATED);
    let read_jobs = |conn: &mut PgConnection| {
        diesel::sql_query(
            "SELECT id, (params -> 'response_enqueued' = 'true'::jsonb) AS released
             FROM mp_platform.async_job WHERE tenant_id = $1 AND kind = 'im.device_ready'",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .load::<ReadyJob>(conn)
        .unwrap()
    };
    assert!(read_jobs(&mut observer).is_empty());
    let mut job_id = None;
    for request_id in [1, 2] {
        let request = ApiRequest {
            request_id,
            app_id,
            method_id: ApiMethodId::ApiUpdatesGetstate as i32,
            ..Default::default()
        };
        let frame = session
            .seal(&uk::request_message(request_id as u64, &request, 10_000))
            .unwrap()
            .remove(0);
        framed_send_binary(
            &mut socket,
            frame,
            "synchronize before releasing DeviceReady",
        )
        .await;
        let reply = collect_wire2_until(&mut socket, &session, |messages| {
            messages.iter().any(|message| {
                matches!(message.fields, Fields::Response { request_id: received, .. } if received == request_id as u64)
            })
        }).await;
        assert!(
            reply
                .iter()
                .find_map(|message| uk::decode_response(message).ok())
                .unwrap()
                .success
        );
        let observed = timeout(Duration::from_secs(3), async {
            loop {
                let rows = read_jobs(&mut observer);
                assert!(rows.len() <= 1);
                if let Some(job) = rows.first().filter(|job| job.released) {
                    break job.id;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the successful response must release its held job");
        assert_eq!(*job_id.get_or_insert(observed), observed);
    }
    socket.send(WsMessage::Close(None)).await.unwrap();
}
