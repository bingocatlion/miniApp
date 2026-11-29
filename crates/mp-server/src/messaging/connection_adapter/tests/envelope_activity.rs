//! WebSocket account sync activity under the restricted PostgreSQL IM role.

use super::*;
use chrono::{DateTime, TimeDelta};
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager as DieselConnectionManager, CustomizeConnection, Pool};
use diesel::sql_types::{Nullable, Timestamptz, Uuid as SqlUuid};
use diesel::{Connection as _, PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::ApiInvokeModeValue;
use im_protocol::wire2::channel::now_us;
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use im_protocol::wire2::{session::DefaultAcceptPolicy, ClientEndpoint, SealingConnection};
use mp_im::protocol::websocket::WsOutboundConnection;

#[derive(Debug)]
pub(super) struct ImAppRole;

impl CustomizeConnection<PgConnection, diesel::r2d2::Error> for ImAppRole {
    /// Runs repository writes using the same privilege boundaries as the IM service.
    fn on_acquire(&self, conn: &mut PgConnection) -> Result<(), diesel::r2d2::Error> {
        conn.batch_execute("SET ROLE ab_im_app")
            .map_err(diesel::r2d2::Error::QueryError)
    }
}

#[derive(Debug, PartialEq, QueryableByName)]
struct SyncTimes {
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    first_state_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Timestamptz)]
    last_seen_at: DateTime<Utc>,
}

/// Reads the timestamps of an authorization in the test tenant.
fn sync_times(conn: &mut PgConnection, scope: &AuthSessionScope) -> Option<SyncTimes> {
    use diesel::OptionalExtension;

    diesel::sql_query(
        "SELECT created_at, first_state_at, last_seen_at
         FROM ab_im.im_sync_sessions WHERE tenant_id = $1 AND auth_session_id = $2",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.auth_session_id)
    .get_result(conn)
    .optional()
    .unwrap()
}

/// Creates an IM app mapping for a fresh tenant within the PostgreSQL fixture.
pub(super) fn create_activity_app(conn: &mut PgConnection) -> (Uuid, i64) {
    let tenant_id = Uuid::new_v4();
    let app_id = i64::try_from(tenant_id.as_u128() & 0x0000_ffff_ffff_ffff).unwrap();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain)
             VALUES ('{tenant_id}', 'WebSocket activity', '{tenant_id}.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
             VALUES ('{tenant_id}', {app_id}, mp_platform.uuid_v7(), 'sandbox');",
    ))
    .unwrap();
    (tenant_id, app_id)
}

/// Negotiates a transport and binds an authorization using the real online registry.
async fn bind_activity_connection(
    server: &ProtocolServer,
    scope: &AuthSessionScope,
    name: String,
    negotiated: bool,
    gate: Option<ResumeGate>,
) {
    let server = server.message_server().read().await;
    let keys = server.key_manager();
    let mut config = wire2_compat::client_config(TEST_CLIENT_STATIC_KEY);
    config.server_key = keys.pinned_key().unwrap();
    if negotiated {
        config.offer.capabilities = vec![MESSAGE_ENVELOPE_V2.to_owned()];
    }
    let (mut client, init) = ClientEndpoint::connect(config, ClientAuth::default()).unwrap();
    let mut endpoint = keys.endpoint(TransportKind::Wss);
    let now = now_us();
    let (_, response) = endpoint.on_frame(&init, now).unwrap();
    let (_, finish) = client.on_frame(&response[0]).unwrap();
    endpoint.on_frame(&finish[0], now).unwrap();
    let session = endpoint.session().unwrap();
    assert_eq!(session.has_capability(MESSAGE_ENVELOPE_V2), negotiated);
    let (tx, _rx) = mpsc::unbounded_channel();
    server
        .register_device_connection(
            scope.device_id,
            SealingConnection::new(WsOutboundConnection::new(name.clone(), None, tx), session),
        )
        .await
        .unwrap();
    server
        .bind_authenticated_connection(
            &name,
            scope.device_id,
            scope.protocol_session_id,
            scope.user_id,
            scope.app_id,
            scope.auth_session_id.to_string(),
            scope.tenant_id.to_string(),
        )
        .unwrap();
    let registry = server.online_registry();
    if let Some(gate) = gate {
        assert!(registry.restore_resume_gate(&name, gate));
    } else {
        registry
            .mark_connection_role(&name, im_protocol::server::ConnectionRole::Normal)
            .unwrap();
    }
}

/// Seeds a synchronized authorization with an activity time set by the PostgreSQL clock.
fn seed_online_activity(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    age_hours: i32,
) -> SyncTimes {
    use diesel::sql_types::{BigInt, Integer};

    diesel::sql_query(
        "INSERT INTO ab_im.im_sync_sessions
             (tenant_id, app_id, user_id, device_id, auth_session_id, created_at, first_state_at, last_seen_at)
         VALUES ($1, $2, $3, $4, $5, now() - interval '4 days', now() - interval '3 days',
                 now() - make_interval(hours => $6))
         RETURNING created_at, first_state_at, last_seen_at",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<SqlUuid, _>(scope.auth_session_id)
    .bind::<Integer, _>(age_hours)
    .get_result(conn)
    .unwrap()
}

/// Waits for a real PostgreSQL write while the async timer uses the test clock.
async fn wait_for_online_refresh(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    before: &SyncTimes,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        if sync_times(conn, scope).unwrap().last_seen_at > before.last_seen_at {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "hourly scan must refresh the stale authorization of a pushable v2 connection"
        );
        tokio::task::yield_now().await;
    }
}

/// Exercises the real server lifecycle, multi-batch writes, and the daily database threshold.
#[actix_rt::test]
async fn should_refresh_only_pushable_v2_authorizations_until_server_shutdown() {
    let _guard = connection_adapter_test_lock();
    let url = crate::test_support::database_url("online v2 sync activity");
    let mut conn = PgConnection::establish(&url).unwrap();
    let scope = |(tenant_id, app_id)| AuthSessionScope {
        tenant_id,
        app_id,
        user_id: 9753,
        device_id: ws_test_device_id(),
        protocol_session_id: 9853,
        auth_session_id: Uuid::new_v4(),
    };
    let app = create_activity_app(&mut conn);
    let other_app = create_activity_app(&mut conn);
    let pool = Pool::builder()
        .connection_customizer(Box::new(ImAppRole))
        .max_size(2)
        .build(DieselConnectionManager::new(url))
        .unwrap();
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut server = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
        .await
        .unwrap();
    server.set_device_profile_pool(pool);
    server
        .message_server()
        .read()
        .await
        .key_manager()
        .set_accept_policy(Arc::new(DefaultAcceptPolicy {
            capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
            ..Default::default()
        }));
    let mut refreshable = Vec::new();
    for index in 0..=501 {
        let login = scope(if index == 501 { other_app } else { app });
        let times = seed_online_activity(&mut conn, &login, 48);
        bind_activity_connection(
            &server,
            &login,
            format!("main-{index}"),
            true,
            Some(ResumeGate::Synchronized),
        )
        .await;
        refreshable.push((login, times));
    }
    bind_activity_connection(
        &server,
        &refreshable[0].0,
        "same-login".into(),
        true,
        Some(ResumeGate::Synchronized),
    )
    .await;

    let mut untouched = Vec::new();
    for (index, negotiated, gate, age_hours) in [
        (0, true, Some(ResumeGate::FileTransferOnly), 48),
        (1, true, Some(ResumeGate::Pending), 48),
        (2, true, None, 48),
        (3, false, None, 48),
        (4, true, Some(ResumeGate::Synchronized), 23),
    ] {
        let login = scope(app);
        let times = seed_online_activity(&mut conn, &login, age_hours);
        bind_activity_connection(
            &server,
            &login,
            format!("excluded-{index}"),
            negotiated,
            gate,
        )
        .await;
        untouched.push((login, times));
    }
    let later = scope(app);
    let later_before = seed_online_activity(&mut conn, &later, 48);
    tokio::time::pause();
    server.start().await.unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(3599)).await;
    assert_eq!(
        sync_times(&mut conn, &refreshable[0].0).unwrap(),
        refreshable[0].1
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    // Drive the timer wheel past its millisecond rounding of the exact deadline.
    tokio::time::sleep(Duration::from_millis(2)).await;
    for (login, before) in &refreshable {
        wait_for_online_refresh(&mut conn, login, before).await;
        let current = sync_times(&mut conn, login).unwrap();
        assert_eq!(current.created_at, before.created_at);
        assert_eq!(current.first_state_at, before.first_state_at);
    }
    for (login, before) in &untouched {
        assert_eq!(sync_times(&mut conn, login).as_ref(), Some(before));
    }
    assert_eq!(sync_times(&mut conn, &later).unwrap(), later_before);
    let refreshed = sync_times(&mut conn, &refreshable[0].0).unwrap();
    bind_activity_connection(
        &server,
        &later,
        "later".into(),
        true,
        Some(ResumeGate::Synchronized),
    )
    .await;
    tokio::time::advance(Duration::from_secs(3600)).await;
    tokio::time::sleep(Duration::from_millis(2)).await;
    wait_for_online_refresh(&mut conn, &later, &later_before).await;
    assert_eq!(sync_times(&mut conn, &refreshable[0].0).unwrap(), refreshed);

    server.request_shutdown().await.unwrap();
    assert!(!server.is_running().await);
    let after_stop = scope(app);
    let after_stop_before = seed_online_activity(&mut conn, &after_stop, 48);
    bind_activity_connection(
        &server,
        &after_stop,
        "after-stop".into(),
        true,
        Some(ResumeGate::Synchronized),
    )
    .await;
    tokio::time::advance(Duration::from_secs(7200)).await;
    tokio::time::sleep(Duration::from_millis(2)).await;
    tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(50)))
        .await
        .unwrap();
    assert_eq!(
        sync_times(&mut conn, &after_stop).unwrap(),
        after_stop_before
    );
}

struct ActivityProbe(i32);

impl im_protocol::server::RpcHandler for ActivityProbe {
    /// Supplies a response without invoking synchronization or writing activity itself.
    fn handle(
        &self,
        _context: &im_protocol::RpcContext,
        _params: &[u8],
    ) -> im_protocol::ProtocolResult<Vec<u8>> {
        Ok(vec![1])
    }

    /// Identifies a file or ordinary RPC.
    fn method_id(&self) -> i32 {
        self.0
    }

    /// Bounds the probe like the other short WebSocket handlers.
    fn timeout(&self) -> Duration {
        Duration::from_secs(3)
    }
}

impl im_protocol::server::StreamRpcHandler for ActivityProbe {
    /// Identifies the stream used as a main connection's first RPC.
    fn method_id(&self) -> i32 {
        self.0
    }

    /// Generates one item behind the stream role check.
    fn open(
        &self,
        _context: &im_protocol::RpcContext,
        _params: &[u8],
    ) -> im_protocol::ProtocolResult<im_protocol::server::RpcItemStream> {
        Ok(Box::pin(futures_util::stream::iter([Ok(vec![1])])))
    }
}

/// Verifies fresh authorization, media reauthentication, and both main-connection RPC paths.
#[actix_rt::test]
async fn should_record_sync_activity_only_for_the_verified_login_and_main_role() {
    let _guard = connection_adapter_test_lock();
    let _jwt_secret = EnvVarGuard::set("JWT_SECRET", Some("default-secret"));
    let url = crate::test_support::database_url("WebSocket v2 sync activity");
    let mut conn = PgConnection::establish(&url).unwrap();
    let (tenant_id, app_id) = create_activity_app(&mut conn);
    let scope = AuthSessionScope {
        tenant_id,
        app_id,
        user_id: 9752,
        device_id: ws_test_device_id(),
        protocol_session_id: 9852,
        auth_session_id: Uuid::new_v4(),
    };
    let sibling = AuthSessionScope {
        auth_session_id: Uuid::new_v4(),
        protocol_session_id: 9853,
        ..scope.clone()
    };
    let pool = Pool::builder()
        .connection_customizer(Box::new(ImAppRole))
        .max_size(3)
        .build(DieselConnectionManager::new(url))
        .unwrap();
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    storage
        .store_device_record(DeviceRecord {
            device_id: scope.device_id,
            symmetric_key: vec![7; 32],
            device_info: None,
            user_id: None,
            created_at: 0,
            expires_at: i64::MAX,
        })
        .await
        .unwrap();
    let mut server = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
        .await
        .unwrap();
    let auth = Arc::new(AuthService::new().with_refresh_session_repository(Arc::new(
        ExactScopeRefreshSessionRepository {
            active_scope: scope.clone(),
        },
    )));
    let access_token = auth.generate_access_token(&scope).unwrap();
    server.set_auth_service(auth);
    server.set_device_profile_pool(pool);
    let file = ApiMethodId::ApiFileGetFsConfig as i32;
    let unary = ApiMethodId::ApiHelpGetconfig as i32;
    let stream = crate::messaging::wire2_streams::HOST_SUBSCRIBE_INVOCATION_METHOD_ID;
    {
        let mut server = server.message_server().write().await;
        server
            .key_manager()
            .set_accept_policy(Arc::new(DefaultAcceptPolicy {
                capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
                ..Default::default()
            }));
        for method in [file, unary] {
            server
                .rpc_server_mut()
                .register_handler(Box::new(ActivityProbe(method)));
        }
        server
            .rpc_server_mut()
            .register_stream_handler(Arc::new(ActivityProbe(stream)));
    }
    let manager = Arc::new(ConnectionManager::new());
    let deps = TestWsRouteDeps {
        protocol_server: Arc::new(server),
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
    let mut config = wire2_compat::client_config(TEST_CLIENT_STATIC_KEY);
    config.offer.capabilities = vec![MESSAGE_ENVELOPE_V2.to_owned()];
    let mut scenario_times = None;
    let mut sibling_times = None;
    for (method, refresh) in [
        (None, false),
        (Some(file), false),
        (Some(stream), true),
        (Some(unary), false),
        (Some(unary), true),
    ] {
        let (_, mut framed) = awc::Client::new()
            .ws(srv.url("/ws"))
            .connect()
            .await
            .unwrap();
        let client =
            ClientEndpoint::connect(config.clone(), token_auth(access_token.clone())).unwrap();
        let (session, states) = drive_wire2_handshake(&mut framed, client).await;
        assert_eq!(states.last().unwrap().0, session_state::AUTHENTICATED);
        timeout(Duration::from_secs(3), async {
            while manager.get_connection_count().await != 1 {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let before = sync_times(&mut conn, &scope)
            .expect("verified v2 authorization must create a sync session before the first RPC");
        assert_eq!(before.first_state_at, None);
        if let Some(method) = method {
            let expected = scenario_times.as_ref().unwrap();
            assert_eq!(&before, expected, "reauthentication must preserve the row");
            let request = ApiRequest {
                request_id: 1,
                app_id,
                method_id: method,
                invoke_mode: if method == file {
                    ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32
                } else {
                    0
                },
                ..Default::default()
            };
            let frame = session
                .seal(&uk::request_message(1, &request, 10_000))
                .unwrap()
                .remove(0);
            framed_send_binary(&mut framed, frame, "select role for activity").await;
            let messages = collect_wire2_until(&mut framed, &session, |messages| {
                messages
                    .iter()
                    .any(|m| matches!(m.fields, Fields::Response { request_id: 1, .. }))
            })
            .await;
            assert!(
                messages
                    .iter()
                    .find_map(|m| uk::decode_response(m).ok())
                    .unwrap()
                    .success,
                "{method:?}"
            );
            let after = sync_times(&mut conn, &scope).unwrap();
            assert_eq!(after.created_at, before.created_at);
            assert_eq!(after.first_state_at, None);
            assert_eq!(sync_times(&mut conn, &sibling), sibling_times);
            if refresh {
                assert!(after.last_seen_at - before.last_seen_at >= TimeDelta::hours(1));
                scenario_times = Some(after);
            } else {
                assert_eq!(after.last_seen_at, before.last_seen_at);
            }
        } else {
            assert_eq!(before.last_seen_at, before.created_at);
        }
        if method.is_none() || (method == Some(unary) && !refresh) {
            // Seed old rows to exercise the age predicate without modifying the monotonic trigger.
            conn.batch_execute(&format!(
                "DELETE FROM ab_im.im_sync_sessions WHERE tenant_id = '{tenant_id}';
                 INSERT INTO ab_im.im_sync_sessions
                    (tenant_id, app_id, user_id, device_id, auth_session_id, created_at, last_seen_at)
                 SELECT '{tenant_id}', {app_id}, {}, {}, auth, now() - interval '4 hours',
                        now() - interval '2 hours'
                 FROM unnest(ARRAY['{}'::uuid, '{}'::uuid]) AS auth;",
                scope.user_id, scope.device_id, scope.auth_session_id, sibling.auth_session_id,
            ))
            .unwrap();
            scenario_times = sync_times(&mut conn, &scope);
            sibling_times = sync_times(&mut conn, &sibling);
        }
        framed.send(WsMessage::Close(None)).await.unwrap();
        drop(framed);
        timeout(Duration::from_secs(3), async {
            while manager.get_connection_count().await != 0 {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}
