//! PostgreSQL contract for deterministic platform device IDs in the existing IM registry.

use std::sync::Barrier;

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[path = "support/im_load_spans.rs"]
mod im_load_spans;

#[allow(dead_code)]
#[path = "support/wire2_socket.rs"]
mod wire2_socket;

#[cfg(feature = "redis-cache")]
#[path = "im_platform_device_id_postgres_test/standalone_process.rs"]
mod standalone_process;

use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};
use diesel::{Connection, OptionalExtension, PgConnection, QueryableByName, RunQueryDsl};
use mp_server::messaging::protocol_id_allocator::ProtocolIdAllocator;
use mp_server::messaging::protocol_storage::register_platform_device_id;
use mp_server::repository::diesel_impl::TenantTx;
use mp_server::repository::RepositoryError;
use uuid::Uuid;

const FIXTURE_TENANT_WRAP_KEY: [u8; 32] = [0x17; 32];
const FIXTURE_TENANT_WRAP_REF: &str = "tenant-test-wrap";

#[derive(QueryableByName)]
struct DeviceOwner {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    device_key_id: Option<Uuid>,
}

#[derive(QueryableByName)]
struct ProtocolUserId {
    #[diesel(sql_type = BigInt)]
    im_user_id: i64,
}

/// Calls the mapping entry point in the same tenant transaction as credential issuance.
fn allocate_protocol_user(conn: &mut PgConnection, tenant: Uuid, subject: Uuid) -> i64 {
    TenantTx::run(conn, tenant, |conn| {
        ProtocolIdAllocator::allocate_platform_user_id_in_tx(conn, tenant, subject)
    })
    .expect("allocate a tenant-scoped platform IM user")
    .expect("the platform user is active")
}

/// Verifies all first requests observe the same persisted mapping.
#[test]
fn should_allocate_single_im_user_when_concurrent_first_requests() {
    // given
    let url = pg_test_db::fresh_database_url("platform_im_user_id");
    let tenant = Uuid::now_v7();
    let subject = Uuid::now_v7();
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'Users', 'im-user-id.example');
         INSERT INTO public.users (id, tenant_id, username, email, password_hash)
         VALUES (549755813888, '{tenant}', 'legacy', 'legacy@im-user-id.example', 'legacy');
         INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source)
         VALUES ('{subject}', '{tenant}', 'im-concurrent-user', 'native');"
    ))
    .unwrap();
    let barrier = Barrier::new(10);

    // when
    let ids = std::thread::scope(|scope| {
        let requests: Vec<_> = (0..10)
            .map(|_| {
                scope.spawn(|| {
                    let mut conn = PgConnection::establish(&url).unwrap();
                    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
                    barrier.wait();
                    allocate_protocol_user(&mut conn, tenant, subject)
                })
            })
            .collect();
        requests
            .into_iter()
            .map(|request| request.join().unwrap())
            .collect::<Vec<_>>()
    });

    // then
    let rows = diesel::sql_query(
        "SELECT im_user_id FROM mp_im.user_map WHERE tenant_id = $1 AND mp_user_id = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(subject)
    .load::<ProtocolUserId>(&mut conn)
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].im_user_id, 549755813889);
    assert_eq!(ids, vec![rows[0].im_user_id; 10]);
}

/// Verifies that an unavailable or foreign subject never gets a new mapping.
#[test]
fn should_reject_im_user_allocation_when_subject_is_unavailable_or_foreign() {
    let url = pg_test_db::fresh_database_url("platform_im_scope");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let subject = Uuid::now_v7();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain)
         VALUES ('{tenant}', 'Subject tenant', 'im-subject.example'),
                ('{other_tenant}', 'Other tenant', 'im-foreign.example');
         INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source, state)
         VALUES ('{subject}', '{tenant}', 'im-unavailable-user', 'native', 'banned');
         SET ROLE mp_auth_app;"
    ))
    .unwrap();

    assert_eq!(
        TenantTx::run(&mut conn, tenant, |conn| {
            ProtocolIdAllocator::allocate_platform_user_id_in_tx(conn, tenant, subject)
        })
        .unwrap(),
        None
    );
    conn.batch_execute(&format!(
        "RESET ROLE; UPDATE mp_auth.mp_user SET state = 'active' WHERE id = '{subject}';
         SET ROLE mp_auth_app;"
    ))
    .unwrap();
    assert_eq!(
        TenantTx::run(&mut conn, other_tenant, |conn| {
            ProtocolIdAllocator::allocate_platform_user_id_in_tx(conn, other_tenant, subject)
        })
        .unwrap(),
        None
    );
    assert!(TenantTx::run(&mut conn, other_tenant, |conn| {
        ProtocolIdAllocator::allocate_platform_user_id_in_tx(conn, tenant, subject)
    })
    .is_err());

    conn.batch_execute("RESET ROLE").unwrap();
    assert!(
        diesel::sql_query("SELECT im_user_id FROM mp_im.user_map WHERE mp_user_id = $1")
            .bind::<SqlUuid, _>(subject)
            .get_result::<ProtocolUserId>(&mut conn)
            .optional()
            .unwrap()
            .is_none()
    );
}

#[derive(Debug, PartialEq, QueryableByName)]
struct Profile {
    #[diesel(sql_type = Nullable<Text>)]
    nickname: Option<String>,
}

/// Reads the public fields within the requesting IM application's tenant.
fn read_profile(
    conn: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    user_id: i64,
) -> Option<Profile> {
    conn.transaction(|conn| {
        diesel::sql_query("SELECT set_config('ab.tenant_id', $1, true)")
            .bind::<Text, _>(tenant.to_string())
            .execute(conn)?;
        diesel::sql_query("SELECT nickname FROM mp_im.read_protocol_user_profile($1, $2, $3)")
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(app_id)
            .bind::<BigInt, _>(user_id)
            .get_result::<Profile>(conn)
            .optional()
    })
    .expect("read the host-scoped platform profile")
}

/// Reads the current nickname through the active mapped host only.
#[test]
fn should_read_current_platform_profile_when_host_scope_matches() {
    // given
    let url = pg_test_db::fresh_database_url("platform_im_profile");
    let mut seed = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let subject = Uuid::now_v7();
    let host = Uuid::now_v7();
    let other_host = Uuid::now_v7();
    seed.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain)
         VALUES ('{tenant}', 'Profiles', 'im-profile.example'),
                ('{other_tenant}', 'Foreign profiles', 'im-foreign-profile.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
         VALUES ('{host}', '{tenant}', 'hosts_im_profile', 'Profile host', ARRAY['web']),
                ('{other_host}', '{tenant}', 'hosts_im_other', 'Other host', ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 701, '{host}', 'production'), ('{tenant}', 702, '{other_host}', 'production');
         INSERT INTO mp_auth.mp_user
             (id, tenant_id, user_ref, source, host_app_id, host_user_id, nickname)
         VALUES ('{subject}', '{tenant}', 'im-profile-user', 'host', '{host}', 'user_1', 'First name');"
    ))
    .unwrap();
    let id = allocate_protocol_user(&mut seed, tenant, subject);
    let mut reader = PgConnection::establish(&url).unwrap();
    reader.batch_execute("SET ROLE ab_im_app").unwrap();

    // when
    let profile = read_profile(&mut reader, tenant, 701, id).unwrap();

    // then
    assert_eq!(profile.nickname.as_deref(), Some("First name"));
    assert_eq!(read_profile(&mut reader, tenant, 702, id), None);
    assert_eq!(read_profile(&mut reader, other_tenant, 701, id), None);
    seed.batch_execute(&format!(
        "UPDATE mp_auth.mp_user SET nickname = 'Changed name' WHERE id = '{subject}';"
    ))
    .unwrap();
    assert_eq!(
        read_profile(&mut reader, tenant, 701, id)
            .unwrap()
            .nickname
            .as_deref(),
        Some("Changed name")
    );
    use diesel::r2d2::{ConnectionManager as PoolManager, Pool};
    use im_protocol::{
        protocol::{
            api_response, user, users_user_full, ApiMethodId, ApiRequest, UsersGetFullUserResponse,
        },
        server::{
            rpc::RpcHandler,
            session_auth::{AuthenticatedIdentity, PlatformChannelBinding},
            InMemoryServerStorage, MessageServer, ServerConfig,
        },
        RpcContext,
    };
    use mp_server::messaging::connection_manager::ConnectionManager;
    use mp_server::messaging::message_ops_handlers::UsersGetFullUserHandler;
    use mp_server::monitoring::SystemMetrics;
    use mp_server::repository::DatabaseManager;
    use prost::Message;
    use std::sync::Arc;

    let pool = Pool::builder()
        .max_size(1)
        .build(PoolManager::new(format!(
            "{url}&options=-c%20role%3Dab_im_app"
        )))
        .unwrap();
    let mut database = DatabaseManager::with_diesel_pool(pool);
    database.set_system_metrics(Arc::new(SystemMetrics::default()));
    let handler = UsersGetFullUserHandler::new(
        database.user_repository(),
        Arc::new(ConnectionManager::new()),
    );
    let context = |app_id| {
        RpcContext::builder()
            .connection_id("platform-profile".to_owned())
            .session_id(1)
            .device_id(2)
            .user_id(Some(id))
            .tenant_id(Some(tenant.to_string()))
            .app_id(Some(app_id))
            .request_id(3)
            .method_id(ApiMethodId::ApiUsersGetfulluser as i32)
            .timestamp(4)
            .build()
    };
    let response = handler.handle(&context(701), &[]).unwrap();
    let response = UsersGetFullUserResponse::decode(response.as_slice()).unwrap();
    let Some(users_user_full::Kind::UsersUserFull(result)) = response.result.unwrap().kind else {
        panic!("expected a full user response");
    };
    let Some(user::Kind::User(profile)) = &result.users[0].kind else {
        panic!("expected the mapped platform profile");
    };
    assert_eq!(profile.id, id);
    assert_eq!(profile.first_name.as_deref(), Some("Changed"));
    assert_eq!(profile.last_name.as_deref(), Some("name"));
    assert!(matches!(
        handler.handle(&context(702), &[]),
        Err(im_protocol::ProtocolError::RpcError { code: 404, .. })
    ));

    let mut server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    server.rpc_server_mut().register_handler(Box::new(handler));
    let platform = AuthenticatedIdentity {
        user_id: id,
        device_id: 2,
        session_id: 1,
        app_id: 701,
        auth_session_id: Uuid::new_v4().to_string(),
        tenant_id: tenant.to_string(),
        session_expires_at_us: i64::MAX,
        platform_binding: Some(PlatformChannelBinding {
            noise_key_hash: [7; 32],
            device_auth_session_id: None,
        }),
        ..Default::default()
    };
    let request = ApiRequest {
        request_id: 4,
        method_id: ApiMethodId::ApiUsersGetfulluser as i32,
        method: "users.getFullUser".into(),
        ..Default::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let response = runtime.block_on(server.dispatch_identified_request(
        "verified-platform-profile",
        2,
        1,
        Some(&platform),
        request.clone(),
    ));
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("the verified session must read its mapped profile");
    };
    let response = UsersGetFullUserResponse::decode(bytes.as_slice()).unwrap();
    let Some(users_user_full::Kind::UsersUserFull(result)) = response.result.unwrap().kind else {
        panic!("expected a full user response");
    };
    assert!(
        matches!(&result.users[0].kind, Some(user::Kind::User(profile))
        if profile.id == id && profile.first_name.as_deref() == Some("Changed") && profile.username.is_none())
    );

    let other_host = AuthenticatedIdentity {
        app_id: 702,
        ..platform
    };
    let response = runtime.block_on(server.dispatch_identified_request(
        "verified-other-host-profile",
        2,
        1,
        Some(&other_host),
        request,
    ));
    assert!(
        matches!(response.result, Some(api_response::Result::Error(error)) if error.code == 404)
    );

    seed.batch_execute(&format!(
        "UPDATE mp_identity.host_app SET state = 'suspended' WHERE id = '{host}';"
    ))
    .unwrap();
    assert_eq!(read_profile(&mut reader, tenant, 701, id), None);
}

/// Reads the registered platform owner of one protocol device ID.
fn owner(conn: &mut PgConnection, device_id: i64) -> Option<Uuid> {
    diesel::sql_query("SELECT device_key_id FROM ab_im.device_ids WHERE device_id = $1")
        .bind::<BigInt, _>(device_id)
        .get_result::<DeviceOwner>(conn)
        .unwrap()
        .device_key_id
}

/// A pending Wire2 connection cannot invoke retired upstream methods or change identity stores.
#[actix_web::test]
async fn should_reject_retired_methods_on_pending_wire2() {
    use std::sync::Arc;

    use actix_web::{http::StatusCode, test, App};
    use awc::ws::Message as WsMessage;
    use diesel::r2d2::{ConnectionManager, Pool};
    use futures_util::SinkExt;
    use im_protocol::{
        protocol::{ApiMethodId, ApiRequest, AuthSignUpRequest},
        wire2::{
            control::{error_code, session_state, ClientAuth},
            prologue::TransportKind,
            uk, ClientHandshakeConfig, Fields,
        },
    };
    use mp_server::{
        messaging::{
            protocol_server::{ProtocolServer, ProtocolServerConfig},
            protocol_storage::SharedServerStorage,
        },
        repository::DatabaseManager,
    };
    use prost::Message as _;

    #[derive(Debug, PartialEq, Eq, QueryableByName)]
    struct IdentityCounts {
        #[diesel(sql_type = BigInt)]
        terminal_users: i64,
        #[diesel(sql_type = BigInt)]
        im_mappings: i64,
        #[diesel(sql_type = BigInt)]
        core_users: i64,
    }

    /// Captures all three account stores before and after the request.
    fn identity_counts(conn: &mut PgConnection) -> IdentityCounts {
        diesel::sql_query(
            "SELECT (SELECT count(*) FROM mp_auth.mp_user) AS terminal_users,
                    (SELECT count(*) FROM mp_im.user_map) AS im_mappings,
                    (SELECT count(*) FROM public.users) AS core_users",
        )
        .get_result(conn)
        .unwrap()
    }

    let url = pg_test_db::fresh_database_url("im_retired_signup");
    let mut observer = PgConnection::establish(&url).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(url))
        .unwrap();
    let mut protocol = ProtocolServer::new_with_storage(
        ProtocolServerConfig::default(),
        Arc::new(SharedServerStorage::new(Arc::new(
            im_protocol::server::InMemoryServerStorage::new(),
        ))),
    )
    .await
    .unwrap();
    wire2_socket::register_public_gateway(
        &mut protocol,
        Arc::new(DatabaseManager::with_diesel_pool(pool)),
    )
    .await;
    let inventory: serde_json::Value = serde_json::from_str(include_str!(
        "../docs/Backend_RPC_Stub方法清单_2026-07-14.json"
    ))
    .unwrap();
    let methods = inventory["retired_wire2_methods"].as_array().unwrap();
    assert_eq!(
        methods.len(),
        mp_im::protocol::RETIRED_UPSTREAM_METHODS.len()
    );
    let pinned = {
        let server = protocol.message_server().read().await;
        for method in [
            ApiMethodId::ApiChannelsGetfullchannel,
            ApiMethodId::ApiChannelsReadhistory,
            ApiMethodId::ApiMessagesGetforumtopics,
            ApiMethodId::ApiMessagesReorderpinnedforumtopics,
        ] {
            assert!(
                !server.rpc_server().has_handler(method as i32),
                "retired channel or forum RPC {method:?} is still registered"
            );
        }
        for method in methods {
            let id = i32::try_from(method["method_id"].as_i64().unwrap()).unwrap();
            assert!(
                !server.rpc_server().has_handler(id),
                "{method} is still registered"
            );
            assert!(
                !server.rpc_server().has_stream_handler(id),
                "{method} is still registered as a stream"
            );
        }
        for method in [
            ApiMethodId::ApiAuthLogout,
            ApiMethodId::ApiUkAuthLogout,
            ApiMethodId::ApiAccountSetauthorizationttl,
            ApiMethodId::ApiMessagesGetdhconfig,
            ApiMethodId::ApiMessagesGethistory,
            ApiMethodId::ApiUpdatesGetstate,
            ApiMethodId::ApiUpdatesGetchanneldifference,
            ApiMethodId::ApiUsersGetfulluser,
            ApiMethodId::ApiMessagesGetpeersettings,
            ApiMethodId::ApiMessagesGetcustomemojidocuments,
            ApiMethodId::ApiMessagesClearalldrafts,
        ] {
            assert!(server.rpc_server().has_handler(method as i32));
        }
        server.key_manager().pinned_key().unwrap()
    };
    let before = identity_counts(&mut observer);
    let server = wire2_socket::start_socket_server(Arc::new(protocol)).await;
    let (_, mut socket) = awc::Client::new()
        .ws(server.url("/ws"))
        .connect()
        .await
        .unwrap();
    let (state, session) = wire2_socket::open_wire(
        &mut socket,
        ClientHandshakeConfig {
            server_key: pinned,
            app_ref: "im-retired-signup".into(),
            client_build: "retired-signup-contract".into(),
            transport: TransportKind::Wss,
            client_static_private: [0x73; 32],
            offer: Default::default(),
            rekey: Default::default(),
        },
        ClientAuth::default(),
    )
    .await;
    assert_eq!(state, session_state::PENDING_AUTH);

    for (index, method) in methods.iter().enumerate() {
        let method_id = i32::try_from(method["method_id"].as_i64().unwrap()).unwrap();
        let request_id = (index + 1) as u64;
        let params = if method_id == ApiMethodId::ApiAuthSignup as i32 {
            AuthSignUpRequest {
                phone_number: "+15550100000".into(),
                phone_code_hash: "retired-signup-fixture".into(),
                first_name: "Retired".into(),
                last_name: "Signup".into(),
                ..Default::default()
            }
            .encode_to_vec()
        } else {
            Vec::new()
        };
        let request = uk::request_message(
            request_id,
            &ApiRequest {
                request_id: request_id as i64,
                method_id,
                params,
                ..Default::default()
            },
            5_000,
        );
        for frame in session.seal(&request).unwrap() {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        let received = session
            .open(&wire2_socket::read_binary(&mut socket).await)
            .unwrap();
        let reply = received
            .messages
            .iter()
            .find(|message| {
                matches!(message.fields, Fields::Error {
                request_id: id, method_id: wire_method_id
            } if id == request_id && wire_method_id == uk::wire_id(method_id))
            })
            .unwrap_or_else(|| panic!("{method} must have a Wire2 error"));
        assert_eq!(
            uk::decode_status(reply).unwrap().code,
            error_code::METHOD_NOT_SUPPORTED,
            "{method}"
        );
    }
    assert_eq!(identity_counts(&mut observer), before);
    socket.send(WsMessage::Close(None)).await.unwrap();
    server.stop().await;

    use mp_server::messaging::integration::configure_integrated_messaging;
    let app = test::init_service(App::new().configure(configure_integrated_messaging)).await;
    for request in [
        test::TestRequest::post().uri("/matchmaking/create"),
        test::TestRequest::post().uri("/matchmaking/1/join"),
        test::TestRequest::post().uri("/matchmaking/1/leave"),
        test::TestRequest::post().uri("/matchmaking/1/finish"),
        test::TestRequest::post().uri("/matchmaking/1/cancel"),
        test::TestRequest::get().uri("/matchmaking/1"),
        test::TestRequest::get().uri("/matchmaking/search"),
        test::TestRequest::post().uri("/feed/posts/1/2/favorite"),
        test::TestRequest::post().uri("/feed/messages/bind"),
        test::TestRequest::get().uri("/feed/messages/1/2/reference"),
        test::TestRequest::post().uri("/feed/posts/1/2/unfavorite"),
        test::TestRequest::post().uri("/feed/posts/1/2/share"),
        test::TestRequest::get().uri("/feed/posts/1/2/interaction"),
        test::TestRequest::post().uri("/feed/authors/1/follow"),
        test::TestRequest::post().uri("/feed/authors/1/unfollow"),
        test::TestRequest::get().uri("/feed/authors/1/follow-state"),
    ] {
        assert_eq!(
            test::call_service(&app, request.to_request())
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
}

/// Legacy channel discovery and recommendation are absent from the messaging router.
#[actix_web::test]
async fn should_not_mount_retired_channel_http_routes() {
    use actix_web::{http::StatusCode, test, App};
    use mp_server::messaging::integration::configure_integrated_messaging;

    let app = test::init_service(App::new().configure(configure_integrated_messaging)).await;
    for path in ["/channels/discover", "/channels/recommend"] {
        let response =
            test::call_service(&app, test::TestRequest::get().uri(path).to_request()).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

/// Scylla snapshots written before retirement retain their opaque fields when other state changes.
#[test]
fn retired_social_fields_survive_snapshot_updates() {
    use mp_server::repository::state_backed_chat_channel::PersistedChatChannelState;
    use serde_json::{json, to_value};

    let mut previous = to_value(PersistedChatChannelState::default()).unwrap();
    previous["next_matchmaking_id"] = json!(11);
    previous["next_matchmaking_template_id"] = json!(4);
    previous["matchmaking"] = json!({"10": {"title": "Group session"}});
    previous["matchmaking_templates"] = json!({"3": {"title": "Template"}});
    let timestamp = "2026-11-30T00:00:00Z";
    previous["next_feed_share_id"] = json!(7);
    previous["feed_message_refs"] = json!({
        "1:2": {
            "channel_id": 1,
            "message_id": 2,
            "feed_id": "feed-1",
            "source_channel_id": null,
            "source_message_id": null,
            "created_at": timestamp,
            "updated_at": timestamp
        }
    });
    previous["feed_item_favorites"] = json!({"23|feed-1": timestamp});
    previous["feed_item_shares"] = json!({
        "6": {
            "share_id": 6,
            "feed_id": "feed-1",
            "user_id": 23,
            "target": null,
            "favorited": true,
            "favorite_count": 1,
            "share_count": 1,
            "created_at": timestamp
        }
    });
    previous["feed_author_follows"] = json!({"23:42": timestamp});
    previous["next_topic_id"] = json!(17);
    previous["join_requests"] = json!({
        "3:9": {
            "channel_id": 3,
            "user_id": 9,
            "requested_at": timestamp,
            "source": "legacy-approval"
        }
    });
    previous["topics"] = json!({
        "16": {
            "id": 16,
            "channel_id": 3,
            "title": "Archived topic",
            "icon_color": null,
            "icon_emoji_id": null,
            "creator_id": 9,
            "pinned": false,
            "closed": true,
            "message_count": 1,
            "last_message_id": 27,
            "created_at": timestamp,
            "updated_at": timestamp,
            "extensions": {"source": "legacy-forum"}
        }
    });
    let mut snapshot: PersistedChatChannelState = serde_json::from_value(previous.clone()).unwrap();
    snapshot.next_chat_id += 1;
    previous["next_chat_id"] = json!(snapshot.next_chat_id);
    assert_eq!(to_value(snapshot).unwrap(), previous);
}

/// A snapshot first written by the new release can still be read during a rolling deployment.
#[test]
fn retired_social_fields_have_legacy_defaults_in_new_snapshots() {
    use mp_server::repository::state_backed_chat_channel::PersistedChatChannelState;
    use serde_json::{json, to_value};

    let fresh = to_value(PersistedChatChannelState::default()).unwrap();
    assert_eq!(fresh["next_topic_id"], json!(1));
    assert_eq!(fresh["join_requests"], json!({}));
    assert_eq!(fresh["topics"], json!({}));
}

/// Platform activation rejects both fresh legacy authentication and old shared resume tokens.
#[actix_web::test]
async fn should_reject_legacy_wire2_identity_when_platform_authority_is_configured() {
    use std::sync::Arc;

    use awc::ws::Message as WsMessage;
    use diesel::r2d2::{ConnectionManager, Pool};
    use futures_util::SinkExt;
    use im_protocol::wire2::{
        control::{session_state, ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2},
        prologue::TransportKind,
        ClientHandshakeConfig,
    };
    use mp_server::{
        messaging::{
            protocol_server::{ProtocolServer, ProtocolServerConfig},
            protocol_storage::SharedServerStorage,
            wire2_auth::{PlatformSessionAuthenticator, Wire2EnvelopeHost},
        },
        repository::{AuthSessionScope, DatabaseManager},
        worker::SystemClock,
    };

    // given
    let url = pg_test_db::fresh_database_url("im_platform_gateway_cutover");
    let mut seed = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let app_ref = "platform-cutover";
    seed.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'Cutover', 'cutover.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
         VALUES ('{host}', '{tenant}', 'hosts_platform_cutover', 'Cutover host', ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 814, '{host}', 'production');"
    )).unwrap();
    let gateway_pool = Pool::builder()
        .max_size(3)
        .build(ConnectionManager::new(format!(
            "{url}&options=-c%20role%3Dab_im_app"
        )))
        .unwrap();
    let services = Arc::new(DatabaseManager::with_diesel_pool(
        Pool::builder()
            .max_size(2)
            .build(ConnectionManager::new(url))
            .unwrap(),
    ));
    let start = async |platform_session_authenticator| {
        let mut protocol = ProtocolServer::new_with_storage(
            ProtocolServerConfig {
                wire2_envelope_hosts: vec![Wire2EnvelopeHost {
                    app_ref: app_ref.to_owned(),
                    app_id: 814,
                    tenant_id: tenant,
                }],
                platform_session_authenticator,
                ..Default::default()
            },
            Arc::new(SharedServerStorage::new(Arc::new(
                im_protocol::server::InMemoryServerStorage::new(),
            ))),
        )
        .await
        .unwrap();
        protocol.set_device_profile_pool(gateway_pool.clone());
        wire2_socket::register_public_gateway(&mut protocol, services.clone()).await;
        let pinned = protocol
            .message_server()
            .read()
            .await
            .key_manager()
            .pinned_key()
            .unwrap();
        (
            wire2_socket::start_socket_server(Arc::new(protocol)).await,
            pinned,
        )
    };
    let noise_private = [0x39; 32];
    let scope = AuthSessionScope {
        tenant_id: tenant,
        app_id: 814,
        user_id: 10,
        device_id: im_protocol::wire2::device_id_for_static_key(
            &im_protocol::wire2::keys::x25519_public(&noise_private),
        ),
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    let token =
        wire2_socket::issue_test_login(services.auth_refresh_session_repository().as_ref(), &scope)
            .await;
    let handshake = |server_key| ClientHandshakeConfig {
        server_key,
        app_ref: app_ref.to_owned(),
        client_build: "platform-cutover-test".to_owned(),
        transport: TransportKind::Wss,
        client_static_private: noise_private,
        offer: ClientOffer {
            capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
            ..Default::default()
        },
        rekey: Default::default(),
    };
    let (old_gateway, old_key) = start(None).await;
    let (_, mut socket) = awc::Client::new()
        .ws(old_gateway.url("/ws"))
        .connect()
        .await
        .unwrap();
    let credential = ClientAuth {
        access_token: token,
        ..Default::default()
    };
    let (status, session, _) =
        wire2_socket::open_wire_with_state(&mut socket, handshake(old_key), credential.clone())
            .await;
    assert_eq!(status, session_state::AUTHENTICATED, "{:?}", session.reason);
    assert!(!session.resume_token.is_empty());
    socket.send(WsMessage::Close(None)).await.unwrap();
    drop(socket);
    wait_for_platform_resume(&mut seed, scope.auth_session_id).await;
    old_gateway.stop().await;

    // when
    let authority = Arc::new(PlatformSessionAuthenticator::new(
        gateway_pool.clone(),
        &[0x36; 32],
        Arc::new(SystemClock),
    ));
    let (platform_gateway, platform_key) = start(Some(authority)).await;
    let connect = || awc::Client::new().ws(platform_gateway.url("/ws")).connect();
    let (_, mut socket) = connect().await.unwrap();
    let (fresh_status, fresh, _) = wire2_socket::open_wire_with_state(
        &mut socket,
        handshake(platform_key.clone()),
        credential,
    )
    .await;
    drop(socket);
    let (_, mut socket) = connect().await.unwrap();
    let (resume_status, resumed, _) = wire2_socket::open_wire_with_state(
        &mut socket,
        handshake(platform_key),
        ClientAuth {
            resume_token: session.resume_token,
            ..Default::default()
        },
    )
    .await;

    // then
    assert_eq!(
        (fresh_status, resume_status),
        (session_state::PENDING_AUTH, session_state::RESUME_REJECTED),
    );
    assert_eq!(fresh.reason.unwrap().safe_message, "CREDENTIALS_REJECTED");
    assert_eq!(resumed.reason.unwrap().safe_message, "RESUME_TOKEN_UNKNOWN");
    drop(socket);
    platform_gateway.stop().await;
}

/// Exercises the generated OAuth route with an actual bound device, certificate and IM JWT.
#[rstest::rstest]
#[case::device_session(false, None)]
#[case::user_access_token(true, None)]
#[case::demo_alice(false, Some("sample-alice"))]
#[case::demo_bob(true, Some("sample-bob"))]
#[actix_web::test]
async fn should_issue_im_credentials_when_device_session_bound(
    #[case] user_access: bool,
    #[case] demo_user: Option<&str>,
) {
    exercise_bound_platform_credentials(user_access, demo_user, false, None, None).await;
}

/// Connects two independent Wire2 listeners to the same authoritative platform sessions and resume store.
async fn assert_independent_gateway_resume(
    pool: &mp_server::db::DbPool,
    authority: &mp_im::protocol::platform_auth::PlatformSessionAuthenticator,
    app_scope: mp_im::protocol::Wire2EnvelopeHost,
    mut handshake: im_protocol::wire2::ClientHandshakeConfig,
    credential: &str,
) {
    use actix_web::{web, App, HttpServer};
    use im_protocol::server::{
        InMemoryServerStorage, MessageServer, ServerConfig, ServerKeyManager,
    };
    use im_protocol::wire2::channel::now_us;
    use im_protocol::wire2::control::{session_state, ClientAuth};
    use im_protocol::wire2::{ServerKeySet, SignedKeySet};
    use mp_im::protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway};
    use mp_im::protocol::{PostgresResumeStore, Wire2Gateway};
    use std::{net::TcpListener, sync::Arc, time::Duration};

    let root = ed25519_dalek::SigningKey::from_bytes(&[0x82; 32]);
    let start = |seed| {
        let keys = ServerKeyManager::new(ServerKeySet::single_active([seed; 32], now_us() - 1));
        let signed = serde_json::to_string(&keys.signed_key_set(1, &root)).unwrap();
        let mut auth = Wire2Gateway::default();
        auth.install_envelope_policy(std::slice::from_ref(&app_scope), &keys)
            .unwrap();
        auth.set_shared_resume(Arc::new(PostgresResumeStore::new(pool.clone())));
        let gateway = Arc::new(
            Wire2WebSocketGateway::new(
                MessageServer::with_key_manager(
                    Arc::new(InMemoryServerStorage::new()),
                    ServerConfig::default(),
                    keys,
                ),
                auth.session_auth(|policy| Arc::new(authority.with_application_policy(policy))),
                tokio::runtime::Handle::current(),
                Wire2WebSocketConfig {
                    platform_credentials_only: true,
                    ..Default::default()
                },
            )
            .with_signed_keyset(signed),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let app_gateway = gateway.clone();
        let server = HttpServer::new(move || {
            App::new()
                .app_data(web::Data::from(app_gateway.clone()))
                .configure(Wire2WebSocketGateway::<InMemoryServerStorage>::configure)
        })
        .workers(1)
        .disable_signals()
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        actix_web::rt::spawn(server);
        (gateway, address, handle)
    };

    let client = awc::Client::new();
    let root_key = root.verifying_key();
    let discover = |address: std::net::SocketAddr| {
        let client = client.clone();
        async move {
            let mut response = client
                .get(format!("http://{address}/v2/wire/keyset"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), 200);
            let document: SignedKeySet = response.json().await.unwrap();
            document.select_active(&root_key, now_us()).unwrap()
        }
    };
    let (origin, origin_address, origin_handle) = start(0x81);
    let (target, target_address, target_handle) = start(0x83);
    handshake.server_key = discover(origin_address).await;
    let origin_url = format!("ws://{origin_address}/ws/integrated");
    let (_, mut socket) = awc::Client::new()
        .ws(origin_url.as_str())
        .connect()
        .await
        .unwrap();
    let (state, established, _) = wire2_socket::open_wire_with_state(
        &mut socket,
        handshake.clone(),
        ClientAuth {
            access_token: credential.to_owned(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(state, session_state::AUTHENTICATED);
    assert!(!established.resume_token.is_empty());
    origin_handle.stop(false).await;
    assert!(origin.drain(Duration::from_secs(3)).await);
    drop(socket);

    let resume = ClientAuth {
        resume_token: established.resume_token,
        ..Default::default()
    };
    let target_key = discover(target_address).await;
    assert_ne!(handshake.server_key.key_id, target_key.key_id);
    handshake.server_key = target_key;
    let target_url = format!("ws://{target_address}/ws/integrated");
    let (_, mut socket) = awc::Client::new()
        .ws(target_url.as_str())
        .connect()
        .await
        .unwrap();
    let (state, resumed, _) =
        wire2_socket::open_wire_with_state(&mut socket, handshake.clone(), resume.clone()).await;
    assert_eq!(state, session_state::RESUMED);
    assert_ne!(resumed.resume_token, resume.resume_token);
    let (_, mut replay) = awc::Client::new()
        .ws(target_url.as_str())
        .connect()
        .await
        .unwrap();
    let (state, rejected, _) =
        wire2_socket::open_wire_with_state(&mut replay, handshake, resume).await;
    assert_eq!(state, session_state::RESUME_REJECTED);
    assert_eq!(
        rejected.reason.unwrap().safe_message,
        "RESUME_TOKEN_UNKNOWN"
    );
    target_handle.stop(false).await;
    assert!(target.drain(Duration::from_secs(3)).await);
    println!("INDEPENDENT_GATEWAY_RESUME_PASS");
}

/// Exercises the release-length connection with a real clock and standard 900-second credentials.
#[actix_web::test]
#[ignore = "20-minute platform IM soak test"]
async fn should_keep_platform_im_online_for_twenty_minutes() {
    exercise_bound_platform_credentials(false, Some("sample-alice"), true, None, None).await;
}

/// An SDK host connects to the exact trusted WSS address returned by the real Auth service.
#[actix_web::test]
async fn should_open_platform_im_at_issued_wss_endpoint() {
    run_platform_wss_case("should_open_platform_im_at_issued_wss_endpoint", None).await;
}

/// The app session obtains its own OAuth bearer and closes the authenticated socket on unbind.
#[actix_web::test]
async fn should_open_and_close_bound_app_session_im_over_wss() {
    run_platform_wss_case(
        "should_open_and_close_bound_app_session_im_over_wss",
        Some(BoundAppCase::Full),
    )
    .await;
}

/// Runs the staged two-host acceptance command against real Auth, PostgreSQL and Wire2.
#[actix_web::test]
async fn should_complete_g4_im_gate_for_two_bound_hosts() {
    run_platform_wss_case(
        "should_complete_g4_im_gate_for_two_bound_hosts",
        Some(BoundAppCase::Gate(GatewayRepository::Postgres)),
    )
    .await;
}

/// Keeps bound SDK messaging on the PostgreSQL authority when native repositories use ScyllaDB.
#[cfg(feature = "scylla-backend")]
#[actix_web::test]
async fn should_deliver_and_resume_bound_im_with_scylla_repositories() {
    run_platform_wss_case(
        "should_deliver_and_resume_bound_im_with_scylla_repositories",
        Some(BoundAppCase::Gate(GatewayRepository::Scylla)),
    )
    .await;
}

/// Reads canonical history, a push dialog, and the read watermark with native Scylla repositories.
#[cfg(feature = "scylla-backend")]
#[actix_web::test]
async fn should_read_bound_im_timelines_with_scylla_repositories() {
    run_platform_wss_case(
        "should_read_bound_im_timelines_with_scylla_repositories",
        Some(BoundAppCase::ScyllaEnvelopeReads),
    )
    .await;
}

/// Runs the authenticated protocol load client against the real local gateway.
#[actix_web::test]
async fn should_measure_im_delivery_with_authenticated_wire2_connections() {
    run_platform_wss_case(
        "should_measure_im_delivery_with_authenticated_wire2_connections",
        Some(BoundAppCase::LoadGate),
    )
    .await;
}

/// Uses PostgreSQL for both platform authority and the endpoint repository.
#[actix_web::test]
async fn should_rotate_and_clear_platform_push_tokens_in_postgres() {
    run_platform_wss_case(
        "should_rotate_and_clear_platform_push_tokens_in_postgres",
        Some(BoundAppCase::PushTokens(GatewayRepository::Postgres)),
    )
    .await;
}

/// Retains PostgreSQL platform authority while mutating endpoints in real ScyllaDB.
#[cfg(feature = "scylla-backend")]
#[actix_web::test]
async fn should_rotate_and_clear_platform_push_tokens_in_scylla() {
    run_platform_wss_case(
        "should_rotate_and_clear_platform_push_tokens_in_scylla",
        Some(BoundAppCase::PushTokens(GatewayRepository::Scylla)),
    )
    .await;
}

/// The native host binding opens the app's Wire2 link and retains its offline queue.
#[actix_web::test]
async fn should_reconnect_bound_native_im_over_wss() {
    run_platform_wss_case(
        "should_reconnect_bound_native_im_over_wss",
        Some(BoundAppCase::NativeBinding),
    )
    .await;
}

/// Exercises two independently loaded Swift SDKs on the real credential and message path.
#[actix_web::test]
#[ignore = "requires an SDK compiled with the generated Swift bindings"]
async fn should_reconnect_bound_swift_im_over_wss() {
    run_platform_wss_case(
        "should_reconnect_bound_swift_im_over_wss",
        Some(BoundAppCase::GeneratedIm(GeneratedImProbe::SwiftSdk)),
    )
    .await;
}

/// Runs the iOS demo adapter over the same real transport as the SDK probe.
#[actix_web::test]
#[ignore = "requires a native iOS host demo probe built with the Swift SDK"]
async fn should_reconnect_bound_swift_host_demo_im_over_wss() {
    run_platform_wss_case(
        "should_reconnect_bound_swift_host_demo_im_over_wss",
        Some(BoundAppCase::GeneratedIm(GeneratedImProbe::SwiftHostDemo)),
    )
    .await;
}

/// Runs the same dual-host contract through the generated Kotlin/JNA SDK.
#[actix_web::test]
#[ignore = "requires an SDK compiled with the generated Kotlin JVM bindings"]
async fn should_reconnect_bound_kotlin_im_over_wss() {
    run_platform_wss_case(
        "should_reconnect_bound_kotlin_im_over_wss",
        Some(BoundAppCase::GeneratedIm(GeneratedImProbe::Kotlin)),
    )
    .await;
}

/// Drives two Android SDK instances running in the instrumentation app.
#[actix_web::test]
#[ignore = "requires the Android IM instrumentation APK and an Android device"]
async fn should_reconnect_bound_android_im_over_wss() {
    run_platform_wss_case(
        "should_reconnect_bound_android_im_over_wss",
        Some(BoundAppCase::GeneratedIm(GeneratedImProbe::Android)),
    )
    .await;
}

/// Runs the two Android SDK instances through separately launched Auth and IM processes.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
#[ignore = "requires the Android instrumentation APK, Android device and packaged Auth and Wire2 binaries"]
async fn should_reconnect_bound_android_im_through_standalone_gateway() {
    run_platform_wss_case(
        "should_reconnect_bound_android_im_through_standalone_gateway",
        Some(BoundAppCase::PackagedGeneratedIm(GeneratedImProbe::Android)),
    )
    .await;
}

/// Measures Android SDK cold start and main-thread Store calls using the signed launch fixture.
#[actix_web::test]
#[ignore = "requires the Android host SDK performance instrumentation APK"]
async fn should_measure_android_host_sdk_cold_start_and_store() {
    run_platform_wss_case(
        "should_measure_android_host_sdk_cold_start_and_store",
        Some(BoundAppCase::SdkPerf(SdkPerfPlatform::Android)),
    )
    .await;
}

/// Measures the iOS demo from a cold process through the same signed Store workload.
#[actix_web::test]
#[ignore = "requires the iOS host SDK performance XCUITest bundle"]
async fn should_measure_ios_host_sdk_cold_start_and_store() {
    run_platform_wss_case(
        "should_measure_ios_host_sdk_cold_start_and_store",
        Some(BoundAppCase::SdkPerf(SdkPerfPlatform::Ios)),
    )
    .await;
}

/// Validates the real Android and iOS demo screens against the same Wire2 message journal.
#[actix_web::test]
#[ignore = "requires the Android demo instrumentation and iOS Network UI test bundle"]
async fn should_exchange_bound_android_and_ios_host_im_over_wss() {
    run_platform_wss_case(
        "should_exchange_bound_android_and_ios_host_im_over_wss",
        Some(BoundAppCase::GeneratedIm(GeneratedImProbe::AndroidIos)),
    )
    .await;
}

/// Runs the two mobile demo screens against separately launched Auth and IM processes.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
#[ignore = "requires both mobile demo test bundles and the packaged Auth and Wire2 binaries"]
async fn should_exchange_bound_android_and_ios_host_im_through_standalone_gateway() {
    run_platform_wss_case(
        "should_exchange_bound_android_and_ios_host_im_through_standalone_gateway",
        Some(BoundAppCase::PackagedGeneratedIm(
            GeneratedImProbe::AndroidIos,
        )),
    )
    .await;
}

/// Drives the Harmony ArkTS host API and real N-API addon in two local Node processes.
#[actix_web::test]
#[ignore = "requires the Harmony real-kernel IM addon and typed host probe"]
async fn should_reconnect_bound_harmony_im_over_wss() {
    run_platform_wss_case(
        "should_reconnect_bound_harmony_im_over_wss",
        Some(BoundAppCase::GeneratedIm(GeneratedImProbe::Harmony)),
    )
    .await;
}

/// Exchanges messages between the Harmony controller and the browser demo through packaged Auth and IM.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
#[ignore = "requires the Harmony addon, Chrome demo assets and packaged Auth and Wire2 binaries"]
async fn should_exchange_bound_harmony_and_web_host_im_through_standalone_gateway() {
    run_platform_wss_case(
        "should_exchange_bound_harmony_and_web_host_im_through_standalone_gateway",
        Some(BoundAppCase::PackagedGeneratedIm(
            GeneratedImProbe::HarmonyWeb,
        )),
    )
    .await;
}

/// Registers and renews the bound SDK device's signed P2P endpoint on the real gateway.
#[actix_web::test]
async fn should_register_a_certified_p2p_endpoint_from_the_bound_sdk() {
    run_platform_wss_case(
        "should_register_a_certified_p2p_endpoint_from_the_bound_sdk",
        Some(BoundAppCase::PeerRegistration(GatewayRepository::Postgres)),
    )
    .await;
}

/// Keeps certified P2P state in PostgreSQL when the gateway uses ScyllaDB repositories.
#[cfg(feature = "scylla-backend")]
#[actix_web::test]
async fn should_persist_bound_p2p_with_scylla_repositories() {
    run_platform_wss_case(
        "should_persist_bound_p2p_with_scylla_repositories",
        Some(BoundAppCase::PeerRegistration(GatewayRepository::Scylla)),
    )
    .await;
}

/// Exercises signed launches and ticket-scoped IM callbacks in the generated browser host.
#[actix_web::test]
#[ignore = "requires Chrome and a generated MP_TEST_WASM_HOST_PKG"]
async fn should_emit_bound_im_readiness_in_a_browser_host() {
    run_platform_wss_case(
        "should_emit_bound_im_readiness_in_a_browser_host",
        Some(BoundAppCase::BrowserHost),
    )
    .await;
}

/// Bounds the real-clock observation and the IM credential lifetime for an application fixture.
#[derive(Clone, Copy)]
enum BoundAppCase {
    Full,
    Gate(GatewayRepository),
    #[cfg(feature = "scylla-backend")]
    ScyllaEnvelopeReads,
    LoadGate,
    NativeBinding,
    PushTokens(GatewayRepository),
    GeneratedIm(GeneratedImProbe),
    #[cfg(feature = "redis-cache")]
    PackagedGeneratedIm(GeneratedImProbe),
    SdkPerf(SdkPerfPlatform),
    PeerRegistration(GatewayRepository),
    BrowserHost,
    Resume,
    GatewayShutdown,
    Readiness {
        observation_secs: u64,
        credential_ttl_secs: i64,
    },
}

/// Selects the platform-specific transport for the shared signed performance workload.
#[derive(Clone, Copy)]
enum SdkPerfPlatform {
    Android,
    Ios,
}

impl SdkPerfPlatform {
    /// Returns the harness path variable and its receipt marker.
    fn adapter(self) -> (&'static str, &'static str) {
        match self {
            Self::Android => ("MP_TEST_F6_ANDROID_SDK_PERF", "ANDROID_SDK_PERF_RECEIPT "),
            Self::Ios => ("MP_TEST_F6_IOS_SDK_PERF", "IOS_SDK_PERF_RECEIPT "),
        }
    }
}

/// Selects the capabilities and transcript of a generated SDK or demo probe.
#[derive(Clone, Copy)]
enum GeneratedImProbe {
    SwiftSdk,
    SwiftHostDemo,
    Kotlin,
    Android,
    AndroidIos,
    Harmony,
    HarmonyWeb,
    WebHost,
}

impl GeneratedImProbe {
    /// Names the environment variable containing the selected executable.
    fn program_env(self) -> &'static str {
        match self {
            Self::SwiftSdk => "MP_TEST_F6_IM_SWIFT",
            Self::SwiftHostDemo => "MP_TEST_F7_IM_SWIFT_DEMO",
            Self::Kotlin => "MP_TEST_F6_IM_KOTLIN",
            Self::Android | Self::AndroidIos => "MP_TEST_F6_IM_ANDROID",
            Self::Harmony | Self::HarmonyWeb => "MP_TEST_F7_IM_HARMONY",
            Self::WebHost => "MP_TEST_F7_IM_WEB_DEMO",
        }
    }

    /// Returns the native probe's standard input/output protocol name.
    fn runtime(self) -> &'static str {
        match self {
            Self::SwiftSdk | Self::SwiftHostDemo => "SWIFT",
            Self::Kotlin => "KOTLIN",
            Self::Android | Self::AndroidIos => "ANDROID",
            Self::Harmony | Self::HarmonyWeb => "HARMONY_NAPI",
            Self::WebHost => "WEB_HOST",
        }
    }

    /// Selects the receiving platform. Single-platform contracts use the same probe twice.
    fn right(self) -> Self {
        match self {
            Self::AndroidIos => Self::SwiftHostDemo,
            Self::HarmonyWeb => Self::WebHost,
            _ => self,
        }
    }

    /// Enables developer authorization routes for probes that exercise their lifecycle.
    fn developer_auth(self) -> bool {
        matches!(self, Self::SwiftSdk | Self::Kotlin)
    }

    /// Enables the local Store fixture for the SDK probe that exercises it.
    fn store(self) -> bool {
        matches!(self, Self::SwiftSdk)
    }

    /// Identifies the two host surfaces in the independent gateway's delivery receipt.
    #[cfg(feature = "redis-cache")]
    fn packaged_receipt(self) -> &'static str {
        match self {
            Self::Android => "BOUND_ANDROID_STANDALONE_PASS",
            Self::AndroidIos => "BOUND_ANDROID_IOS_STANDALONE_PASS",
            Self::HarmonyWeb => "BOUND_HARMONY_WEB_STANDALONE_PASS",
            _ => unreachable!("expected a paired packaged host probe"),
        }
    }
}

/// Selects the gateway's native repository backend independently of platform identity.
#[derive(Clone, Copy, Debug)]
enum GatewayRepository {
    Postgres,
    #[cfg(feature = "scylla-backend")]
    Scylla,
}

impl GatewayRepository {
    /// Selects a relocated process only when the matching package fixture was requested.
    fn uses_packaged_gateway(self) -> bool {
        match self {
            Self::Postgres => std::env::var_os("MP_TEST_STANDALONE_AUTH_BIN").is_some(),
            #[cfg(feature = "scylla-backend")]
            Self::Scylla => std::env::var_os("MP_TEST_PACKAGED_SCYLLA_BIN").is_some(),
        }
    }
}

/// Stopping the HTTP worker must persist its still-authenticated Wire2 link on the protocol runtime.
#[actix_web::test]
async fn should_persist_bound_im_resume_when_the_gateway_worker_stops() {
    run_platform_wss_case(
        "should_persist_bound_im_resume_when_the_gateway_worker_stops",
        Some(BoundAppCase::GatewayShutdown),
    )
    .await;
}

/// A lost bearer must resume through AppSession and recover five offline messages.
#[actix_web::test]
async fn should_resume_bound_app_im_after_bearer_loss() {
    run_platform_wss_case(
        "should_resume_bound_app_im_after_bearer_loss",
        Some(BoundAppCase::Resume),
    )
    .await;
}

/// A normal CI run exercises the same public readiness contract with an early renewal.
#[actix_web::test]
async fn should_keep_bound_app_im_ready_during_credential_renewal() {
    run_platform_wss_case(
        "should_keep_bound_app_im_ready_during_credential_renewal",
        Some(BoundAppCase::Readiness {
            observation_secs: 5,
            credential_ttl_secs: 121,
        }),
    )
    .await;
}

/// Observes the public AppSession connection at the full G3 duration and release TTL.
#[actix_web::test]
#[ignore = "20-minute bound application IM readiness soak"]
async fn should_keep_bound_app_im_ready_for_twenty_minutes() {
    run_platform_wss_case(
        "should_keep_bound_app_im_ready_for_twenty_minutes",
        Some(BoundAppCase::Readiness {
            observation_secs: 20 * 60,
            credential_ttl_secs: 900,
        }),
    )
    .await;
}

/// Trusts the generated fixture certificate only in the test process.
async fn run_platform_wss_case(case: &str, bound_app: Option<BoundAppCase>) {
    const TLS_DIR_ENV: &str = "MP_TEST_IM_WSS_TLS_DIR";
    if let Some(dir) = std::env::var_os(TLS_DIR_ENV) {
        let directory = std::path::PathBuf::from(dir);
        Box::pin(exercise_bound_platform_credentials(
            true,
            Some("sample-bob"),
            false,
            Some(&directory),
            bound_app,
        ))
        .await;
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("tls.conf");
    std::fs::write(
        &config,
        "[req]\nprompt = no\ndistinguished_name = dn\nx509_extensions = ext\n[dn]\nCN = localhost\n[ext]\nsubjectAltName = IP:127.0.0.1\nbasicConstraints = critical,CA:FALSE\n",
    ).unwrap();
    let cert = directory.path().join("cert.pem");
    let key = directory.path().join("tls.key");
    let generated = tokio::process::Command::new("openssl")
        .args([
            "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config",
        ])
        .arg(config)
        .arg("-out")
        .arg(&cert)
        .arg("-keyout")
        .arg(key)
        .output()
        .await
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", case, "--nocapture", "--include-ignored"])
        .env(TLS_DIR_ENV, directory.path())
        .env("SSL_CERT_FILE", cert)
        .kill_on_drop(true);
    if matches!(
        bound_app,
        Some(BoundAppCase::Resume | BoundAppCase::Readiness { .. })
    ) {
        let status = command.status().await.unwrap();
        assert!(
            status.success(),
            "bound IM WSS fixture exited with {status}"
        );
        return;
    }
    let test = command.output().await.unwrap();
    assert!(
        test.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&test.stdout),
        String::from_utf8_lossy(&test.stderr)
    );
    for line in String::from_utf8_lossy(&test.stdout)
        .lines()
        .filter(|line| {
            line.starts_with("G3_IM_RECEIPT ")
                || line.starts_with("G4_IM_RECEIPT ")
                || line.starts_with("IM_LOAD_RECEIPT ")
                || line.starts_with("WASM_HOST_BRIDGE_RECEIPT ")
                || line.starts_with("BOUND_P2P_LISTENER_PASS ")
                || line.starts_with("BOUND_ANDROID_IOS_P2P_PASS ")
                || line.starts_with("BOUND_ANDROID_P2P_RECEIVER_UI_PASS ")
                || line.starts_with("BOUND_ANDROID_P2P_DUAL_UI_PASS ")
                || line.starts_with("BOUND_IOS_P2P_DUAL_UI_PASS ")
                || line.starts_with("BOUND_HARMONY_P2P_PANEL_PASS ")
                || line.starts_with("BOUND_SWIFT_IM_PASS ")
                || line.starts_with("BOUND_SWIFT_HOST_DEMO_IM_PASS ")
                || line.starts_with("BOUND_IM_MESSAGE_JOURNAL_PASS ")
                || line.starts_with("BOUND_IOS_PUSH_OPEN_PASS ")
                || line.starts_with("BOUND_ANDROID_PUSH_OPEN_PASS ")
                || line.starts_with("BOUND_SWIFT_STORE_PASS ")
                || line.starts_with("BOUND_SWIFT_DEVELOPER_AUTH_PASS ")
                || line.starts_with("BOUND_KOTLIN_IM_PASS ")
                || line.starts_with("BOUND_KOTLIN_DEVELOPER_AUTH_PASS ")
                || line.starts_with("BOUND_ANDROID_IM_PASS ")
                || line.starts_with("BOUND_ANDROID_STANDALONE_PASS ")
                || line.starts_with("BOUND_ANDROID_IOS_IM_PASS ")
                || line.starts_with("BOUND_ANDROID_IOS_STANDALONE_PASS ")
                || line.starts_with("BOUND_HARMONY_WEB_STANDALONE_PASS ")
                || line.starts_with("BOUND_HARMONY_WEB_IM_PASS ")
                || line.starts_with("ANDROID_SDK_PERF_RECEIPT ")
                || line.starts_with("IOS_SDK_PERF_RECEIPT ")
                || line.starts_with("BOUND_HARMONY_NAPI_IM_PASS ")
                || line.starts_with("BOUND_HARMONY_PUSH_SDK_PASS ")
                || line.starts_with("BOUND_HARMONY_PUSH_CONTROLLER_PASS ")
                || line.starts_with("PLATFORM_PUSH_LIFECYCLE_PASS ")
        })
    {
        println!("{line}");
    }
}

/// Runs the same gate used by the staging operator, with a live local delivery consumer.
async fn verify_g3_im_gate(
    protocol: &mp_server::messaging::protocol_server::ProtocolServer,
    fixture: serde_json::Value,
    app_id: i64,
) {
    let receipt = run_im_gate(protocol, "g3-im.sh", fixture, 120, None).await;
    assert_eq!(receipt["gate"], "g3-im");
    assert_eq!(receipt["wireMajor"], 2);
    assert_eq!(receipt["appId"], app_id);
    assert!(receipt["convSeq"].as_i64().unwrap() > 0);
    assert!(Uuid::parse_str(receipt["messageRef"].as_str().unwrap()).is_ok());
    println!("G3_IM_RECEIPT {receipt}");
}

/// Invokes an operator gate while delivering committed updates from the real local gateway.
async fn run_im_gate(
    protocol: &mp_server::messaging::protocol_server::ProtocolServer,
    gate: &str,
    fixture: serde_json::Value,
    timeout_seconds: u64,
    load_connections: Option<&mp_server::messaging::connection_manager::ConnectionManager>,
) -> serde_json::Value {
    use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;
    use std::{
        cell::Cell,
        path::Path,
        process::Stdio,
        sync::Arc,
        time::{Duration, Instant},
    };
    use tokio::io::AsyncWriteExt;
    use tracing::instrument::WithSubscriber;
    use tracing_subscriber::layer::SubscriberExt;

    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/gates")
        .join(gate);
    let mut child = tokio::process::Command::new(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("launch the IM gate");
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(format!("{fixture}\n").as_bytes())
        .await
        .unwrap();
    drop(input);
    let consumer = protocol
        .updates_manager()
        .build_event_consumer()
        .unwrap()
        .with_push_delivery(Arc::new(ConnectionManagerPushBridge::new(
            protocol.message_server().clone(),
        )));
    let load_gate = load_connections.is_some();
    let enqueue = im_load_spans::PushEnqueueSamples::default();
    let peak_connections = Cell::new(0);
    let peak_devices = Cell::new(0);
    let pump = async {
        let mut last_snapshot = Instant::now();
        loop {
            consumer.consume_once_async(32).await;
            if let Some(connections) = load_connections {
                if last_snapshot.elapsed() >= Duration::from_millis(250) {
                    let online = connections.get_connection_count().await;
                    peak_connections.set(peak_connections.get().max(online));
                    let (devices, _) = protocol.get_stats().await;
                    peak_devices.set(peak_devices.get().max(devices));
                    last_snapshot = Instant::now();
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    let pump = async {
        if load_gate {
            pump.with_subscriber(tracing_subscriber::registry().with(enqueue.clone()))
                .await;
        } else {
            pump.await;
        }
    };
    let output = tokio::select! {
        completed = tokio::time::timeout(Duration::from_secs(timeout_seconds), child.wait_with_output()) =>
            completed.expect("IM gate must finish before its process timeout").unwrap(),
        () = pump => unreachable!("consumer runs until the gate completes"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    if let Some(connections) = load_connections {
        let (count, p95) = enqueue.summary();
        receipt["pushEnqueueSamples"] = serde_json::json!(count);
        receipt["pushEnqueueP95Ms"] = serde_json::json!(p95);
        receipt["peakAuthenticatedConnections"] = serde_json::json!(peak_connections.get());
        receipt["peakRegisteredDevices"] = serde_json::json!(peak_devices.get());
        let authenticated = Cell::new(0);
        let devices = Cell::new(0);
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                authenticated.set(connections.get_connection_count().await);
                devices.set(protocol.get_stats().await.0);
                if authenticated.get() == 0 && devices.get() == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "IM connections did not drain: {} authenticated connections, {} registered devices",
                authenticated.get(),
                devices.get()
            );
        });
        receipt["authenticatedConnectionsAfterDisconnect"] = serde_json::json!(authenticated.get());
        receipt["registeredDevicesAfterDisconnect"] = serde_json::json!(devices.get());
    }
    receipt
}

/// Creates additional bound devices in the disposable database using the platform repositories.
fn seed_im_load_devices(
    seed: &mut PgConnection,
    auth: &mut PgConnection,
    scope: mp_server::repository::diesel_impl::device_key::DeviceScope,
    connections: usize,
) -> Vec<serde_json::Value> {
    use diesel::sql_types::Binary;
    use ed25519_dalek::SigningKey;
    use mp_server::repository::diesel_impl::{
        device_binding::DeviceBindingRepository,
        host_session::{HostSessionRepository, HostSessionRequest},
    };

    let mut devices = Vec::with_capacity(connections - 2);
    for index in 2..connections {
        let id = Uuid::now_v7();
        let mut signing_key = [0x53; 32];
        signing_key[..8].copy_from_slice(&(index as u64).to_be_bytes());
        let mut noise_key = [0x54; 32];
        noise_key[8..16].copy_from_slice(&(index as u64).to_be_bytes());
        let public = SigningKey::from_bytes(&signing_key)
            .verifying_key()
            .to_bytes();
        diesel::sql_query(
            "INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key)
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind::<SqlUuid, _>(id)
        .bind::<SqlUuid, _>(scope.tenant_id)
        .bind::<SqlUuid, _>(scope.host_app_id)
        .bind::<Binary, _>(public.as_slice())
        .execute(seed)
        .unwrap();
        let now = chrono::Utc::now();
        let host = HostSessionRepository::issue(
            auth,
            scope,
            HostSessionRequest {
                host_user_id: &format!("im-load-{index}"),
                profile: None,
                ttl_secs: None,
            },
            now,
        )
        .unwrap();
        let device = DeviceBindingRepository::issue(
            auth,
            scope,
            id,
            &public,
            Some(&host.token.hash()),
            "production",
            now,
        )
        .unwrap();
        devices.push(serde_json::json!({
            "deviceSession": device.token.expose(),
            "ed25519SeedHex": hex::encode(signing_key),
            "noisePrivateKeyHex": hex::encode(noise_key),
        }));
    }
    devices
}

/// Runs the generated browser bindings against the same local platform Auth and gateway.
async fn run_browser_platform_case(
    package: &std::ffi::OsStr,
    fixture: serde_json::Value,
) -> serde_json::Value {
    use std::{path::Path, process::Stdio, time::Duration};
    use tokio::io::AsyncWriteExt;

    let harness = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk/bindings-wasm/tests/im-platform-browser.mjs");
    let mut child = tokio::process::Command::new("node")
        .arg(harness)
        .env("MP_TEST_WASM_IM_PLATFORM_PKG", package)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("launch the browser platform credential harness");
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(format!("{fixture}\n").as_bytes())
        .await
        .unwrap();
    drop(input);
    let output = tokio::time::timeout(Duration::from_secs(25), child.wait_with_output())
        .await
        .expect("platform browser harness must finish")
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let body = stdout
        .lines()
        .find_map(|line| line.strip_prefix("WASM_PLATFORM_RESULT "))
        .expect("browser must report a credential result");
    serde_json::from_str(body).unwrap()
}

/// Builds the same isolated identity, Auth service and Wire2 gateway for both acceptance paths.
async fn exercise_bound_platform_credentials(
    user_access: bool,
    demo_user: Option<&str>,
    soak: bool,
    wss: Option<&std::path::Path>,
    bound_app: Option<BoundAppCase>,
) {
    use std::{collections::BTreeSet, sync::Arc};

    use actix_web::{http::header, test, web, App};
    use awc::ws::Message as WsMessage;
    use chrono::{DateTime, Duration, Utc};
    use diesel::r2d2::{ConnectionManager as PoolManager, Pool};
    use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
    use futures_util::{SinkExt, StreamExt};
    use im_protocol::wire2::{
        self,
        control::{session_state, ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2},
        prologue::TransportKind,
        ClientHandshakeConfig,
    };
    use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
    use mp_kernel::{
        device_certificate::SignedDeviceCertificate,
        ids::{OpaqueToken, PublicIdKind, TokenPrefix},
    };
    use mp_sdk_core::{
        im::credentials::{ImCredentialProvider, ImDeviceSigner},
        im_protocol_adapter::ProtocolClientRuntime,
        platform_adapter::TransportType,
        transport_manager::TransportConfig,
    };
    use mp_server::{
        config::AppConfig,
        messaging::{
            protocol_server::{ProtocolServer, ProtocolServerConfig},
            protocol_storage::SharedServerStorage,
            wire2_auth::{PlatformSessionAuthenticator, Wire2EnvelopeHost},
        },
        repository::{
            diesel_impl::{
                device_binding::DeviceBindingRepository,
                device_key::DeviceScope,
                device_session::{DeviceSessionProof, DeviceSessionRepository},
                host_session::{HostSessionRepository, HostSessionRequest},
            },
            DatabaseManager,
        },
        roles::Surface,
        security::kms::LocalKmsEnvelope,
        services::{
            device_certificate::DeviceCertificateService,
            device_token_envelope::{DeviceTokenEnvelopeKeyError, DeviceTokenEnvelopeKeyProvider},
            im_credentials::{ImCredentialService, ImCredentialSettings},
            tenant_key::TenantKeyService,
        },
        surfaces::{self, device_session::DeviceSessionVerifier, SurfaceChains},
        worker::{Clock, SystemClock},
    };

    let app_session = bound_app.is_some();
    let browser_package = (wss.is_some() && !app_session)
        .then(|| std::env::var_os("MP_TEST_WASM_IM_PLATFORM_PKG"))
        .flatten();
    let browser_host_package = matches!(bound_app, Some(BoundAppCase::BrowserHost)).then(|| {
        std::env::var_os("MP_TEST_WASM_HOST_PKG").expect("path to generated Web host bindings")
    });
    let browser_request_listener = if browser_host_package.is_some() {
        Some(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap())
    } else {
        None
    };
    let browser_request_port = browser_request_listener
        .as_ref()
        .map(|listener| listener.local_addr().unwrap().port());

    struct FixturePushKey;

    #[async_trait::async_trait]
    impl DeviceTokenEnvelopeKeyProvider for FixturePushKey {
        /// Provides a transient encryption key for this test's endpoint rows.
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            Ok((1, [0x61; 32]))
        }

        /// Returns only the version issued by this test.
        fn resolve_key(&self, version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            (version == 1)
                .then_some([0x61; 32])
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    struct FixedClock(DateTime<Utc>);
    impl Clock for FixedClock {
        fn now(&self) -> DateTime<Utc> {
            self.0
        }
    }

    struct RenewalSigner {
        key: SigningKey,
        attempts: Arc<std::sync::atomic::AtomicUsize>,
        transient_first: bool,
    }

    #[async_trait::async_trait]
    impl ImDeviceSigner for RenewalSigner {
        /// Simulates one hosted signer outage before producing a valid device proof.
        async fn sign(&self, input: &[u8]) -> mp_sdk_core::errors::Result<[u8; 64]> {
            let previous = self
                .attempts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.transient_first && previous == 0 {
                return Err(mp_sdk_core::errors::SdkError::Network(
                    "test signer unavailable".into(),
                ));
            }
            Ok(self.key.sign(input).to_bytes())
        }
    }

    impl mp_sdk_ffi::PlatformImDeviceSigner for RenewalSigner {
        /// Signs through the same native port used by UniFFI host callbacks.
        fn sign_im_device_proof(&self, input: Vec<u8>) -> Result<Vec<u8>, mp_sdk_ffi::SdkError> {
            self.attempts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.key.sign(&input).to_bytes().to_vec())
        }
    }

    let packaged_probe = match bound_app {
        #[cfg(feature = "redis-cache")]
        Some(BoundAppCase::PackagedGeneratedIm(probe)) => Some(probe),
        _ => None,
    };
    let generated_im = match bound_app {
        Some(BoundAppCase::GeneratedIm(probe)) => Some(probe),
        _ => packaged_probe,
    };
    let use_standalone = std::env::var_os("MP_TEST_STANDALONE_GATEWAY_BIN")
        .filter(|_| demo_user.is_none() && wss.is_none());
    let packaged_backend = match bound_app {
        _ if packaged_probe.is_some() => Some(GatewayRepository::Postgres),
        Some(BoundAppCase::Gate(repository)) if repository.uses_packaged_gateway() => {
            Some(repository)
        }
        _ => None,
    };
    #[cfg(not(feature = "redis-cache"))]
    assert!(
        use_standalone.is_none() && packaged_backend.is_none(),
        "external IM gateway fixtures require the redis-cache feature"
    );
    let packaged_gate = packaged_backend.is_some();
    let url = if use_standalone.is_some() || packaged_gate {
        pg_test_db::fresh_database_url_with_runner("im_credentials_oauth")
    } else {
        pg_test_db::fresh_database_url("im_credentials_oauth")
    };
    if app_session {
        // The WSS harness runs this case in a dedicated child process.
        std::env::set_var("DATABASE_URL", &url);
    }
    let mut seed = PgConnection::establish(&url).unwrap();
    let keys = tempfile::tempdir().unwrap();
    let envelope_file = keys.path().join("wrapper");
    std::fs::write(&envelope_file, FIXTURE_TENANT_WRAP_KEY).unwrap();
    let (tenant, host, app_id, seeded_user) = if let Some(host_user_id) = demo_user {
        let (tenant, host, app_id, user) = seed_im_demo(&url, keys.path(), host_user_id);
        (tenant, host, app_id, Some(user))
    } else {
        let tenant = Uuid::now_v7();
        let host = Uuid::now_v7();
        seed.batch_execute(&format!(
            "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','IM OAuth','im-credentials.example');
             INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms) VALUES
               ('{host}','{tenant}','hosts_im_credentials','Credential host',ARRAY['web']);
             INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
             VALUES ('{tenant}', 714, '{host}', 'production'), ('{tenant}', 715, '{host}', 'sandbox');"
        )).unwrap();
        (tenant, host, 714, None)
    };
    let device = Uuid::now_v7();
    let device_signer = SigningKey::from_bytes(&[0x42; 32]);
    let public_key = device_signer.verifying_key().to_bytes();
    let device_public = hex::encode(public_key);
    seed.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key)
         VALUES ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode('{device_public}','hex'));"
    )).unwrap();
    let restricted = format!("{url}&options=-c%20role%3Dmp_auth_app");
    let mut auth = PgConnection::establish(&restricted).unwrap();
    let pool = Pool::builder()
        .max_size(3)
        .build(PoolManager::new(restricted))
        .unwrap();
    let peer_registration = matches!(bound_app, Some(BoundAppCase::PeerRegistration(_)));
    let live_clock = packaged_gate
        || soak
        || peer_registration
        || matches!(bound_app, Some(BoundAppCase::LoadGate))
        || browser_package.is_some()
        || matches!(bound_app, Some(BoundAppCase::Readiness { .. }));
    let now = DateTime::from_timestamp(Utc::now().timestamp() + if live_clock { 0 } else { 5 }, 0)
        .unwrap();
    let started = now - Duration::seconds(2);
    let clock: Arc<dyn Clock> = if live_clock {
        Arc::new(SystemClock)
    } else {
        Arc::new(FixedClock(now))
    };
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let guest = DeviceSessionRepository::issue(
        &mut auth,
        scope,
        DeviceSessionProof {
            device_key_id: device,
            public_key: &public_key,
            host_session_id: None,
            host_key_environment: "production",
        },
        started,
    )
    .unwrap();
    let host_token = HostSessionRepository::issue(
        &mut auth,
        scope,
        HostSessionRequest {
            host_user_id: demo_user.unwrap_or("test-im-account"),
            profile: None,
            ttl_secs: None,
        },
        started,
    )
    .unwrap();
    let session = DeviceBindingRepository::issue(
        &mut auth,
        scope,
        device,
        &public_key,
        Some(&host_token.token.hash()),
        "production",
        started,
    )
    .unwrap();
    let user = session.user_id.unwrap();
    if let Some(expected) = seeded_user {
        assert_eq!(user, expected);
    }
    let miniapp = Uuid::now_v7();
    let miniapp_id = PublicIdKind::MiniApp.encode(miniapp.as_u128());
    if user_access {
        seed_im_oauth_client(&mut seed, tenant, host, user, miniapp);
    }
    if app_session {
        seed.batch_execute(&format!(
            "UPDATE mp_miniapp.miniapp SET app_id = '{miniapp_id}' WHERE id = '{miniapp}';
             INSERT INTO mp_auth.scope_catalog (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
                VALUES ('im.session', '{{}}', '{{}}', true, true) ON CONFLICT (scope) DO NOTHING;"
        )).unwrap();
    }
    let access = (user_access && !app_session)
        .then(|| seed_im_oauth_access(&mut seed, tenant, user, true, now + Duration::seconds(900)));

    let cert_file = keys.path().join("certificate");
    std::fs::write(&cert_file, [0x31; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &envelope_file).unwrap());
    let config = AppConfig::load_from(
        keys.path(),
        &[
            ("KMS_BACKEND".into(), "local".into()),
            (
                "DEVICE_CERT_SIGNING_KEY_REF".into(),
                format!("local:{}", cert_file.display()),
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
    let certificate_key = VerifyingKey::from_bytes(
        &mp_server::security::kms::DeviceCertificateSigningKey::public_key(signer.as_ref()),
    )
    .unwrap();
    if peer_registration {
        use mp_server::repository::diesel_impl::device_certificate_keys::DeviceCertificateKeyRepository;
        DeviceCertificateKeyRepository::activate(
            &mut seed,
            "fixture:sdk-p2p-registration",
            &certificate_key.to_bytes(),
            Utc::now(),
        )
        .unwrap();
    }
    let secret = [0x29; 32];
    let gateway_pool = Pool::builder()
        .max_size(4)
        .build(PoolManager::new(format!(
            "{url}&options=-c%20role%3Dab_im_app"
        )))
        .unwrap();
    let app_ref = format!("test-platform-im-{app_id}");
    #[cfg(feature = "redis-cache")]
    let packaged_g4 = if let Some(repository) = packaged_backend {
        // Keep packaged-only futures out of the shared WSS fixture's stack frame.
        Some(
            Box::pin(standalone_process::PackagedG4::start(
                repository,
                &url,
                tenant,
                app_id,
                &app_ref,
                &secret,
                packaged_probe.is_some(),
            ))
            .await,
        )
    } else {
        None
    };
    let mut protocol = ProtocolServer::new_with_storage(
        ProtocolServerConfig {
            wire2_envelope_hosts: vec![Wire2EnvelopeHost {
                app_ref: app_ref.to_owned(),
                app_id,
                tenant_id: tenant,
            }],
            platform_session_authenticator: Some(Arc::new(PlatformSessionAuthenticator::new(
                gateway_pool.clone(),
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
    if app_session || browser_package.is_some() {
        protocol.set_device_token_key_provider(Arc::new(FixturePushKey));
    }
    let service_pool = if app_session {
        gateway_pool.clone()
    } else {
        Pool::builder()
            .max_size(2)
            .build(PoolManager::new(url.clone()))
            .unwrap()
    };
    let connections = Arc::new(mp_server::messaging::connection_manager::ConnectionManager::new());
    let gateway_services = match bound_app {
        #[cfg(feature = "scylla-backend")]
        Some(
            BoundAppCase::Gate(GatewayRepository::Scylla)
            | BoundAppCase::PushTokens(GatewayRepository::Scylla)
            | BoundAppCase::PeerRegistration(GatewayRepository::Scylla)
            | BoundAppCase::ScyllaEnvelopeReads,
        ) if !packaged_gate => Arc::new(Box::pin(scylla_push_gateway(tenant, app_id)).await),
        _ => Arc::new(DatabaseManager::with_diesel_pool(service_pool)),
    };
    wire2_socket::register_public_gateway_with_connections(
        &mut protocol,
        Arc::clone(&gateway_services),
        connections.clone(),
    )
    .await;
    let pinned = protocol
        .message_server()
        .read()
        .await
        .key_manager()
        .pinned_key()
        .unwrap();
    let protocol = Arc::new(protocol);
    let socket_server = wire2_socket::start_socket_server(protocol.clone()).await;
    let tls_gateway = if let Some(directory) = wss.filter(|_| !packaged_gate) {
        let mut cert =
            std::io::BufReader::new(std::fs::File::open(directory.join("cert.pem")).unwrap());
        let mut key =
            std::io::BufReader::new(std::fs::File::open(directory.join("tls.key")).unwrap());
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            rustls_pemfile::certs(&mut cert)
                .collect::<Result<_, _>>()
                .unwrap(),
            rustls_pemfile::private_key(&mut key).unwrap().unwrap(),
        )
        .unwrap();
        Some(
            wire2_socket::start_tls_socket_server(protocol.clone(), connections.clone(), tls).await,
        )
    } else {
        None
    };
    let interrupted_link = if !packaged_gate
        && (generated_im.is_some() || matches!(bound_app, Some(BoundAppCase::Resume)))
    {
        Some(InterruptedWssLink::relay(&tls_gateway.as_ref().unwrap().0).await)
    } else {
        None
    };
    #[cfg(feature = "redis-cache")]
    let packaged_link = packaged_g4
        .as_ref()
        .and_then(|gate| gate.interrupted_link.as_ref());
    #[cfg(not(feature = "redis-cache"))]
    let packaged_link: Option<&InterruptedWssLink> = None;
    let endpoint = packaged_link
        .or(interrupted_link.as_ref())
        .map(|link| &link.endpoint)
        .or_else(|| tls_gateway.as_ref().map(|(endpoint, _, _)| endpoint))
        .cloned();
    let settings = ImCredentialSettings::new(
        endpoint
            .clone()
            .unwrap_or_else(|| "wss://im.example.test/ws".to_string()),
        pinned.public,
        "production",
        match bound_app {
            Some(BoundAppCase::Readiness {
                credential_ttl_secs,
                ..
            }) => credential_ttl_secs,
            Some(
                BoundAppCase::Resume
                | BoundAppCase::LoadGate
                | BoundAppCase::GeneratedIm(_)
                | BoundAppCase::BrowserHost
                | BoundAppCase::PushTokens(_)
                | BoundAppCase::GatewayShutdown
                | BoundAppCase::PeerRegistration(_),
            ) => 900,
            _ if wss.is_some() => 121,
            _ => 900,
        },
    )
    .unwrap();
    let userinfo_keys = web::Data::new(TenantKeyService::new(
        pool.clone(),
        kms.clone(),
        FIXTURE_TENANT_WRAP_REF,
    ));
    let oauth_issuer = web::Data::new(mp_server::surfaces::oauth_jwks::JwksRuntime::new(
        pool.clone(),
        clock.clone(),
        None,
    ));
    let cursor_codec = web::Data::new(mp_server::pagination::CursorCodec::from_server_secret(
        b"native authorization list fixture",
    ));
    let issuer = ImCredentialService::new(
        pool.clone(),
        TenantKeyService::new(pool.clone(), kms, FIXTURE_TENANT_WRAP_REF),
        DeviceCertificateService::new(pool.clone(), signer, clock.clone()),
        &secret,
        settings,
        clock.clone(),
    );
    let mut chains = SurfaceChains::offline();
    chains.features.im = !packaged_gate;
    let mut served = BTreeSet::from([Surface::OAuth]);
    let verifier = web::Data::new(DeviceSessionVerifier::new(pool, clock.clone()));
    let issuer = web::Data::new(issuer);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let host_config =
        app_session.then(|| mp_kernel::host_key::GeneratedHostKey::generate().unwrap());
    let (developer_auth, store_enabled) = match bound_app {
        Some(BoundAppCase::GeneratedIm(probe)) => (probe.developer_auth(), probe.store()),
        Some(BoundAppCase::SdkPerf(_)) => (false, true),
        _ => (false, false),
    };
    if developer_auth {
        served.insert(Surface::Open);
        seed.batch_execute(&format!(
            "INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id)
             VALUES ('{tenant}', '{miniapp}', 'production', '{miniapp_id}');
             INSERT INTO mp_auth.scope_catalog
                (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
             VALUES ('openid', '{{}}', '{{}}', false, false) ON CONFLICT (scope) DO NOTHING;
             INSERT INTO mp_saas.tenant_domain (tenant_id,domain,kind,state,verify_token)
             VALUES ('{tenant}','userinfo.fixture.invalid','auth_issuer','active','local-only');"
        ))
        .unwrap();
    }
    let mut devices = std::collections::HashMap::new();
    let peer = host_config.as_ref().map(|config| {
        let mut fixture =
            AppImBindingFixture::new(&miniapp_id, user, device, session.token.expose(), &device_signer);
        fixture.p2p_enabled = peer_registration;
        fixture.store_enabled = store_enabled;
        fixture.request_port = browser_request_port;
        devices.insert(config.host_key.clone(), fixture);
        let peer_config = mp_kernel::host_key::GeneratedHostKey::generate().unwrap();
        let peer_signer = SigningKey::from_bytes(&[0x43; 32]);
        let peer_device = Uuid::now_v7();
        let peer_key = peer_signer.verifying_key().to_bytes();
        let peer_public = hex::encode(peer_key);
        seed.batch_execute(&format!(
            "INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key)
             VALUES ('{peer_device}','{tenant}','{host}',decode(repeat('02',32),'hex'),decode('{peer_public}','hex'));"
        )).unwrap();
        let peer_host_token = HostSessionRepository::issue(
            &mut auth,
            scope,
            HostSessionRequest {
                host_user_id: "sample-alice",
                profile: None,
                ttl_secs: None,
            },
            started,
        ).unwrap();
        let peer_session = DeviceBindingRepository::issue(
            &mut auth, scope, peer_device, &peer_key, Some(&peer_host_token.token.hash()), "production", started,
        ).unwrap();
        let peer_user = peer_session.user_id.unwrap();
        assert_ne!(peer_user, user);
        seed.batch_execute(&format!(
            "INSERT INTO mp_auth.consent (tenant_id, user_id, miniapp_id, scopes)
             VALUES ('{tenant}', '{peer_user}', '{miniapp}', ARRAY['im.session']);"
        )).unwrap();
        let mut peer_fixture = AppImBindingFixture::new(
            &miniapp_id, peer_user, peer_device, peer_session.token.expose(), &peer_signer,
        );
        peer_fixture.p2p_enabled = peer_registration;
        peer_fixture.store_enabled = store_enabled;
        devices.insert(peer_config.host_key.clone(), peer_fixture);
        (peer_config, peer_signer, peer_host_token.token)
    });
    let devices = Arc::new(devices);
    let publish_foreign_key = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let http = {
        use actix_web::{dev::Service, http::header};
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

        let verifier = verifier.clone();
        let issuer = issuer.clone();
        let chains = chains.clone();
        let served = served.clone();
        let devices = devices.clone();
        #[cfg(feature = "redis-cache")]
        let packaged_credentials = packaged_g4.as_ref().map(|gate| gate.credential_endpoint());
        #[cfg(not(feature = "redis-cache"))]
        let packaged_credentials: Option<String> = None;
        let push_owner_pool = browser_request_port.map(|_| gateway_pool.clone());
        let publish_foreign_key = publish_foreign_key.clone();
        let issuer_public_key = certificate_key.to_bytes();
        let foreign_public_key = SigningKey::from_bytes(&[0x46; 32])
            .verifying_key()
            .to_bytes();
        actix_web::HttpServer::new(move || {
            App::new()
                .app_data(verifier.clone())
                .app_data(issuer.clone())
                .app_data(userinfo_keys.clone())
                .app_data(oauth_issuer.clone())
                .app_data(cursor_codec.clone())
                .wrap_fn(move |mut request, service| {
                    // The local probe connects to a random loopback port. Simulate the issuer's
                    // edge routing for issuer-scoped requests before entering the handlers.
                    if developer_auth && (matches!(request.path(), "/oauth2/userinfo" | "/v1/open/authorizations")
                        || request.path().starts_with("/v1/open/authorizations/")) {
                        request.headers_mut().insert(
                            header::HOST, header::HeaderValue::from_static("userinfo.fixture.invalid"),
                        );
                    }
                    service.call(request)
                })
                .configure(|cfg| {
                    if !devices.is_empty() {
                        AppImBindingFixture::mount(cfg, &devices);
                    }
                    if let Some(pool) = push_owner_pool.clone() {
                        cfg.route("/fixture/push-owners", web::get().to(move || {
                            let pool = pool.clone();
                            async move {
                                let total = web::block(move || {
                                    let mut connection = pool.get().unwrap();
                                    mp_server::repository::diesel_impl::TenantTx::run(
                                        &mut connection,
                                        tenant,
                                        |conn| Ok(diesel::sql_query(format!(
                                            "SELECT count(*) AS total FROM ab_im.device_token_endpoint_owners
                                             WHERE tenant_id = '{tenant}' AND app_id = {app_id}"
                                        ))
                                        .get_result::<AllocationCount>(conn)?
                                        .total),
                                    ).unwrap()
                                }).await.unwrap();
                                web::Json(total)
                            }
                        }));
                    }
                    if peer_registration {
                        let publish_foreign_key = publish_foreign_key.clone();
                        cfg.route("/.well-known/jwks.json", web::get().to(move |request: actix_web::HttpRequest| {
                            let key = if publish_foreign_key.load(std::sync::atomic::Ordering::SeqCst) {
                                foreign_public_key
                            } else {
                                issuer_public_key
                            };
                            async move {
                                assert!(!request.headers().contains_key("authorization"));
                                assert!(!request.headers().contains_key("x-device-session"));
                                actix_web::HttpResponse::Ok().json(serde_json::json!({
                                "keys": [
                                    {"kty": "RSA", "alg": "RS256", "kid": "unused"},
                                    {
                                        "kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "use": "sig",
                                        "kid": mp_kernel::device_certificate::signing_key_id(&key),
                                        "x": URL_SAFE_NO_PAD.encode(key),
                                    },
                                ],
                                }))
                            }
                        }));
                    }
                    if let Some(endpoint) = &packaged_credentials {
                        AppImBindingFixture::forward_credentials(cfg, endpoint.clone());
                    }
                    surfaces::configure(cfg, &served, &chains, surfaces::mount_all);
                })
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run()
    };
    let http_handle = http.handle();
    let http_task = actix_web::rt::spawn(http);
    let noise_private = [0x7a; 32];
    let native_fixture = |config: mp_kernel::host_key::GeneratedHostKey,
                          signer: SigningKey,
                          token: &OpaqueToken,
                          noise_key: [u8; 32]| {
        serde_json::json!({
            "app_id": miniapp_id,
            "wire_app_ref": app_ref,
            "wire_endpoint": endpoint.as_deref(),
            "origin": origin,
            "host_key": config.host_key,
            "host_secret": config.secret.as_str(),
            "host_user_token": token.expose(),
            "signer_seed": signer.to_bytes(),
            "signer_public_key": signer.verifying_key().to_bytes(),
            "noise_key": noise_key,
            "bridge_request_id": Uuid::now_v7(),
        })
    };
    if let Some(probe) = generated_im {
        let program_env = probe.program_env();
        let program = std::env::var_os(program_env)
            .unwrap_or_else(|| panic!("{program_env} must point to the native IM probe"));
        let (other_config, other_signer, other_token) = peer.unwrap();
        #[cfg(feature = "redis-cache")]
        if let Some(gate) = packaged_g4.as_ref() {
            // This case runs in a dedicated WSS child. Both adapters inherit its test CA.
            std::env::set_var("SSL_CERT_FILE", gate.tls_certificate());
        }
        verify_bound_generated_im(
            (&program, probe),
            native_fixture(
                host_config.unwrap(),
                device_signer,
                &host_token.token,
                noise_private,
            ),
            native_fixture(other_config, other_signer, &other_token, [0x7b; 32]),
            packaged_probe.is_none().then_some(protocol.as_ref()),
            packaged_link.or(interrupted_link.as_ref()).unwrap(),
            (&mut seed, tenant, app_id),
        )
        .await;
        if let Some((_, gateway, gateway_task)) = tls_gateway {
            gateway.stop(false).await;
            gateway_task.await.unwrap().unwrap();
        }
        socket_server.stop().await;
        http_handle.stop(false).await;
        http_task.await.unwrap().unwrap();
        #[cfg(feature = "redis-cache")]
        if let Some(gate) = packaged_g4 {
            gate.finish_host_pair(probe.packaged_receipt()).await;
        }
        return;
    }
    if matches!(bound_app, Some(BoundAppCase::Gate(_)))
        && (packaged_gate || std::env::var_os("MP_TEST_G3_IM_GATE").is_none())
    {
        let (peer_host, peer_signer, peer_token) = peer.unwrap();
        let account = |host: mp_kernel::host_key::GeneratedHostKey,
                       token: &OpaqueToken,
                       signer: &SigningKey,
                       noise: [u8; 32]| {
            serde_json::json!({
                "hostKey": host.host_key,
                "hostSecret": host.secret.as_str(),
                "hostUserToken": token.expose(),
                "ed25519SeedHex": hex::encode(signer.to_bytes()),
                "noisePrivateKeyHex": hex::encode(noise),
            })
        };
        #[cfg(feature = "redis-cache")]
        let packaged_endpoint = packaged_g4.as_ref().map(|gate| gate.gateway_endpoint());
        #[cfg(not(feature = "redis-cache"))]
        let packaged_endpoint: Option<String> = None;
        let expected_endpoint = packaged_endpoint
            .or_else(|| endpoint.clone())
            .expect("G4 exercises a specific WSS listener");
        let fixture = serde_json::json!({
            "platformOrigin": origin,
            "appId": miniapp_id,
            "wireAppRef": app_ref,
            "expectedEndpoint": expected_endpoint,
            "sender": account(host_config.unwrap(), &host_token.token, &device_signer, noise_private),
            "recipient": account(peer_host, &peer_token, &peer_signer, [0x7b; 32]),
        });
        let run_compatibility = |fixture| {
            let protocol = &protocol;
            async move {
                let (_, gateway, gateway_task) = tls_gateway.expect("compatibility WSS gateway");
                let receipt = Box::pin(run_im_gate(protocol, "g4-im.sh", fixture, 120, None)).await;
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                receipt
            }
        };
        #[cfg(feature = "redis-cache")]
        let receipt = match packaged_g4 {
            Some(gate) => Box::pin(gate.run(fixture)).await,
            None => run_compatibility(fixture).await,
        };
        #[cfg(not(feature = "redis-cache"))]
        let receipt = run_compatibility(fixture).await;
        assert_eq!(receipt["gate"], "g4-im");
        assert_eq!(receipt["verifiedEndpoint"], expected_endpoint);
        assert_eq!(receipt["wireAppId"], app_id);
        assert_eq!(receipt["onlinePositions"], serde_json::json!([1, 2]));
        assert_eq!(
            receipt["offlinePositions"],
            serde_json::json!([3, 4, 5, 6, 7])
        );
        assert_eq!(receipt["onlineMessages"], 2);
        assert_eq!(receipt["offlineMessages"], 5);
        assert_eq!(receipt["ptsDelta"], 5);
        println!("G4_IM_RECEIPT {receipt}");
        socket_server.stop().await;
        http_handle.stop(false).await;
        http_task.await.unwrap().unwrap();
        return;
    }
    let app = test::init_service(
        App::new()
            .app_data(verifier)
            .app_data(issuer)
            .configure(|cfg| surfaces::configure(cfg, &served, &chains, surfaces::mount_all)),
    )
    .await;
    let noise_public = im_protocol::wire2::keys::x25519_public(&noise_private);
    let provider = ImCredentialProvider::new(&origin).unwrap();
    let exchange = || {
        provider.exchange(
            session.token.expose(),
            access.as_ref().map(OpaqueToken::expose),
            &noise_private,
            |payload| std::future::ready(Ok(device_signer.sign(&payload).to_bytes())),
        )
    };
    if let Some((_, gateway, gateway_task)) = tls_gateway {
        let load = matches!(bound_app, Some(BoundAppCase::LoadGate));
        if load || (app_session && std::env::var_os("MP_TEST_G3_IM_GATE").is_some()) {
            let (peer_config, peer_signer, _) = peer.as_ref().unwrap();
            let peer_device_session = &devices[&peer_config.host_key].session;
            let sender = serde_json::json!({
                "deviceSession": session.token.expose(),
                "ed25519SeedHex": hex::encode(device_signer.to_bytes()),
                "noisePrivateKeyHex": hex::encode(noise_private),
            });
            let recipient = serde_json::json!({
                "deviceSession": peer_device_session,
                "ed25519SeedHex": hex::encode(peer_signer.to_bytes()),
                "noisePrivateKeyHex": hex::encode([0x7b; 32]),
            });
            if load {
                let target_connections = std::env::var("MP_TEST_IM_LOAD_CONNECTIONS")
                    .map(|value| value.parse::<usize>().expect("numeric connection count"))
                    .unwrap_or(2);
                assert!((2..=10_000).contains(&target_connections));
                let hold_seconds = if target_connections > 2 { 30 } else { 1 };
                let sample_count = if target_connections > 2 { 50 } else { 3 };
                let mut devices = vec![sender, recipient];
                devices.extend(seed_im_load_devices(
                    &mut seed,
                    &mut auth,
                    scope,
                    target_connections,
                ));
                let receipt = run_im_gate(
                    &protocol,
                    "im-load.sh",
                    serde_json::json!({
                        "authOrigin": origin, "wireAppRef": app_ref, "devices": devices,
                        "holdSeconds": hold_seconds, "sampleCount": sample_count,
                        "rampParallelism": target_connections.min(16),
                    }),
                    if target_connections > 2 { 1800 } else { 120 },
                    Some(connections.as_ref()),
                )
                .await;
                assert_eq!(receipt["gate"], "im-load");
                assert_eq!(receipt["appId"], app_id);
                assert_eq!(receipt["authenticatedConnections"], target_connections);
                assert_eq!(receipt["peakAuthenticatedConnections"], target_connections);
                assert_eq!(receipt["peakRegisteredDevices"], target_connections);
                assert_eq!(receipt["sampleCount"], sample_count);
                assert!(receipt["holdSeconds"].as_f64().unwrap() >= hold_seconds as f64);
                assert!(receipt["deliveryP95Ms"].as_f64().unwrap() > 0.0);
                assert!(receipt["pushEnqueueSamples"].as_u64().unwrap() >= sample_count);
                assert!(receipt["pushEnqueueP95Ms"].as_f64().unwrap() > 0.0);
                println!("IM_LOAD_RECEIPT {receipt}");
            } else {
                verify_g3_im_gate(&protocol, serde_json::json!({
                    "authOrigin": origin, "wireAppRef": app_ref, "sender": sender, "recipient": recipient,
                }), app_id).await;
            }
            gateway.stop(false).await;
            gateway_task.await.unwrap().unwrap();
            socket_server.stop().await;
            http_handle.stop(false).await;
            http_task.await.unwrap().unwrap();
            return;
        }
        if let Some(package) = browser_package {
            let result = run_browser_platform_case(
                &package,
                serde_json::json!({
                    "authOrigin": origin,
                    "certificate": wss.unwrap().join("cert.pem"),
                    "wireAppRef": app_ref,
                    "deviceSession": session.token.expose(),
                    "appAccessToken": access.as_ref().map(OpaqueToken::expose),
                    "noisePrivateKey": hex::encode(noise_private),
                    "signingPrivateKey": hex::encode(device_signer.to_bytes()),
                }),
            )
            .await;
            assert!(result["error"].is_null(), "{result}");
            assert!(result["signatures"].as_i64().unwrap() >= 2);
            let confirmation = result["renewedExpiry"].as_i64().unwrap();
            assert!(confirmation > result["initialExpiry"].as_i64().unwrap());
            #[derive(QueryableByName)]
            struct BrowserExpiry {
                #[diesel(sql_type = BigInt)]
                expiry: i64,
            }
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let row = diesel::sql_query(
                        "SELECT COALESCE(MAX(session_expires_at_us), 0) AS expiry
                         FROM ab_im.wire2_resume_sessions WHERE tenant_id = $1 AND app_id = $2",
                    )
                    .bind::<SqlUuid, _>(tenant)
                    .bind::<BigInt, _>(app_id)
                    .get_result::<BrowserExpiry>(&mut seed)
                    .unwrap();
                    if row.expiry >= confirmation * 1_000_000 {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the browser must reauthenticate before detaching its Wire2 session");
            gateway.stop(false).await;
            gateway_task.await.unwrap().unwrap();
            socket_server.stop().await;
            http_handle.stop(false).await;
            http_task.await.unwrap().unwrap();
            return;
        }
        if let Some(config_secret) = host_config {
            if let Some(BoundAppCase::SdkPerf(platform)) = bound_app {
                let (program_env, receipt_marker) = platform.adapter();
                let program = std::env::var_os(program_env)
                    .unwrap_or_else(|| panic!("{program_env} must point to the device adapter"));
                let mut probe = NativeHostProbe::start(
                    &program,
                    &[],
                    native_fixture(
                        config_secret,
                        device_signer,
                        &host_token.token,
                        noise_private,
                    ),
                )
                .await;
                let transcript = probe.read(receipt_marker).await;
                let receipt: serde_json::Value = serde_json::from_str(&transcript).unwrap();
                println!("{receipt_marker}{receipt}");
                assert_eq!(receipt["bindStoreRounds"], 20);
                for metric in ["coldBuildNs", "coldMainSlices", "workMainSlices"] {
                    assert!(receipt[metric].as_u64().unwrap() > 0, "missing {metric}");
                }
                for metric in ["coldMainMaxNs", "workMainMaxNs"] {
                    assert!(
                        receipt[metric].as_u64().unwrap() <= 16_000_000,
                        "{metric} exceeds 16 ms"
                    );
                }
                if matches!(platform, SdkPerfPlatform::Android) {
                    assert!(receipt["frames"].as_u64().unwrap() > 0);
                    assert_eq!(receipt["frameMetricDrops"], 0);
                }
                assert!(tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    probe.child.wait()
                )
                .await
                .unwrap()
                .unwrap()
                .success());
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            if matches!(bound_app, Some(BoundAppCase::NativeBinding)) {
                let first = bind_native_im_host(
                    (config_secret, device_signer, host_token.token),
                    &origin,
                    &app_ref,
                    &miniapp_id,
                    &keys.path().join("ffi-alice"),
                    noise_private,
                )
                .await;
                let second = bind_native_im_host(
                    peer.unwrap(),
                    &origin,
                    &app_ref,
                    &miniapp_id,
                    &keys.path().join("ffi-bob"),
                    [0x7b; 32],
                )
                .await;
                verify_bound_native_im(&protocol, &first, &second, &mut seed, tenant, app_id).await;
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            if let Some(package) = browser_host_package {
                use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;

                let (peer_key, peer_signer, peer_token) = peer.unwrap();
                let listener = browser_request_listener.unwrap();
                let developer = tokio::spawn(async move {
                    use tokio::io::AsyncReadExt;

                    // Drop the connected TLS peer as soon as Fetch starts its handshake.
                    let (mut socket, _) = listener.accept().await.unwrap();
                    assert_eq!(socket.read_u8().await.unwrap(), 0x16);
                });
                let browser = Box::pin(run_browser_platform_case(
                    &package,
                    serde_json::json!({
                        "scenario": "hostBridge",
                        "authOrigin": origin,
                        "certificate": wss.unwrap().join("cert.pem"),
                        "appId": miniapp_id,
                        "requestId": Uuid::now_v7(),
                        "requestUrl": format!("https://localhost:{}/", browser_request_port.unwrap()),
                        "hostKey": config_secret.host_key,
                        "hostSecret": config_secret.secret.as_str(),
                        "hostUserToken": host_token.token.expose(),
                        "wireAppRef": app_ref,
                        "noisePrivateKey": hex::encode(noise_private),
                        "signingPrivateKey": hex::encode(device_signer.to_bytes()),
                        "signingPublicKey": hex::encode(device_signer.verifying_key().to_bytes()),
                        "peer": {
                            "hostKey": peer_key.host_key,
                            "hostSecret": peer_key.secret.as_str(),
                            "hostUserToken": peer_token.expose(),
                            "noisePrivateKey": hex::encode([0x7b_u8; 32]),
                            "signingPrivateKey": hex::encode(peer_signer.to_bytes()),
                            "signingPublicKey": hex::encode(peer_signer.verifying_key().to_bytes()),
                        },
                        "sendIds": (0..7).map(|_| Uuid::now_v7()).collect::<Vec<_>>(),
                    }),
                ));
                let consumer = protocol
                    .updates_manager()
                    .build_event_consumer()
                    .unwrap()
                    .with_push_delivery(Arc::new(ConnectionManagerPushBridge::new(
                        protocol.message_server().clone(),
                    )));
                let delivery = Box::pin(async {
                    let mut poll = tokio::time::interval(std::time::Duration::from_millis(20));
                    loop {
                        poll.tick().await;
                        consumer.consume_once_async(32).await;
                    }
                });
                let result = tokio::select! {
                    result = browser => result,
                    () = delivery => unreachable!("delivery runs until the browser exits"),
                };
                assert!(result["error"].is_null(), "{result}");
                developer.await.unwrap();
                assert!(result["signatures"].as_i64().unwrap() >= 2);
                assert!(result["packets"].as_i64().unwrap() >= 3);
                assert_eq!(result["offlineRequestCode"], 9001);
                assert_eq!(result["registeredPushOwners"], 1);
                assert_eq!(result["loggedOutPushOwners"], 0);
                assert_eq!(result["onlineMessages"], 2);
                assert_eq!(result["recoveredMessages"], 5);
                println!("WASM_HOST_BRIDGE_RECEIPT {result}");
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            if let Some(probe) =
                std::env::var_os("MP_TEST_F6_P2P_LISTENER").filter(|_| peer_registration)
            {
                let (other_config, other_signer, other_token) = peer.unwrap();
                verify_bound_p2p_link(
                    &probe,
                    native_fixture(
                        config_secret,
                        device_signer,
                        &host_token.token,
                        noise_private,
                    ),
                    native_fixture(other_config, other_signer, &other_token, [0x7b; 32]),
                    &mut seed,
                    app_id,
                )
                .await;
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            let bound_signer = Arc::new(AppImSigner::new(device_signer.clone()));
            let sdk = mp_sdk_core::MpSdkBuilder::new(mp_sdk_core::MpConfig {
                host_key: config_secret.host_key,
                host_secret: config_secret.secret,
                base_url: origin.clone(),
                storage_root: keys.path().join("bound-sdk"),
            })
            .device("bound-device", "ios", bound_signer.clone())
            .im_wire2(&app_ref, noise_private)
            .build()
            .await
            .unwrap();
            let plan = sdk.prepare_launch(&miniapp_id).await.unwrap();
            let bound = sdk
                .bind_app(
                    &miniapp_id,
                    mp_sdk_core::app_session::BindOptions {
                        launch_ticket: plan.ticket.as_deref().unwrap(),
                        host_user_token: Some(host_token.token.expose()),
                    },
                )
                .await
                .unwrap();
            if peer_registration {
                let (peer_sdk, peer_bound) = Box::pin(bind_im_peer(
                    peer.unwrap(),
                    &origin,
                    &app_ref,
                    &miniapp_id,
                    keys.path().join("peer-sdk"),
                ))
                .await;
                Box::pin(verify_sdk_peer_registration(
                    &bound,
                    &peer_bound,
                    &mut seed,
                    tenant,
                    app_id,
                    &publish_foreign_key,
                    match bound_app {
                        #[cfg(feature = "scylla-backend")]
                        Some(BoundAppCase::PeerRegistration(GatewayRepository::Scylla)) => {
                            Some(protocol.as_ref())
                        }
                        _ => None,
                    },
                ))
                .await;
                let discovery = peer_bound.p2p().unwrap();
                peer_sdk.unbind_app(&miniapp_id, true).await.unwrap();
                assert_eq!(discovery.discover().await.unwrap_err().error_code(), 9010);
                sdk.unbind_app(&miniapp_id, true).await.unwrap();
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            assert_eq!(bound.p2p().err().unwrap().error_code(), 3004);
            use mp_sdk_core::readiness::{ConnectionState as Connection, ImState as Im};
            let mut events = bound.subscribe_readiness().unwrap();
            let initial = events.current().unwrap();
            assert_eq!(
                (initial.connection, initial.im),
                (Connection::Offline, Im::Disabled)
            );
            use mp_sdk_core::im::app_runtime::ImEncryption;
            assert_eq!(
                bound
                    .im_with_encryption(ImEncryption::E2ee)
                    .await
                    .err()
                    .unwrap()
                    .error_code(),
                9012
            );
            assert_eq!(events.current().unwrap(), initial);
            let opening_started = std::time::Instant::now();
            let (im, opening) = tokio::join!(
                bound.im_with_encryption(ImEncryption::Plain),
                wait_for_readiness_event(&mut events, Connection::Connecting, Im::Syncing),
            );
            assert_eq!(opening.capabilities, ["im"]);
            let im = im.unwrap();
            assert_eq!(
                bound
                    .im_with_encryption(ImEncryption::E2ee)
                    .await
                    .err()
                    .unwrap()
                    .error_code(),
                9012
            );
            let second = bound.im().await.unwrap();
            assert!(Arc::ptr_eq(&im, &second));
            let runtime = im.runtime().unwrap().clone();
            assert_eq!(runtime.app_id().unwrap(), app_id);
            assert_eq!(
                bound.readiness().unwrap().connection,
                mp_sdk_core::readiness::ConnectionState::Online
            );
            wait_for_readiness_event(&mut events, Connection::Online, Im::CaughtUp).await;
            #[cfg(feature = "scylla-backend")]
            if matches!(bound_app, Some(BoundAppCase::ScyllaEnvelopeReads)) {
                Box::pin(async {
                    let (peer_sdk, peer_bound) = bind_im_peer(
                        peer.unwrap(),
                        &origin,
                        &app_ref,
                        &miniapp_id,
                        keys.path().join("timeline-peer-sdk"),
                    )
                    .await;
                    let (peer_im, _) = open_caught_up_app_im(&peer_bound).await;
                    verify_scylla_envelope_reads(&peer_im, &im, &mut seed, (tenant, app_id)).await;
                    peer_sdk.unbind_app(&miniapp_id, true).await.unwrap();
                })
                .await;
                sdk.unbind_app(&miniapp_id, true).await.unwrap();
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            if let Some(BoundAppCase::PushTokens(store)) = bound_app {
                // The shared WSS fixture is close to the test thread's stack limit.
                Box::pin(async {
                    let (peer_sdk, peer_bound) = bind_im_peer(
                        peer.unwrap(),
                        &origin,
                        &app_ref,
                        &miniapp_id,
                        keys.path().join("push-peer-sdk"),
                    )
                    .await;
                    let peer_im = peer_bound.im().await.unwrap();
                    let endpoints = gateway_services.device_token_endpoint_repository().unwrap();
                    verify_platform_push_token_lifecycle(
                        endpoints.as_ref(),
                        (tenant, app_id),
                        (&sdk, &im),
                        (&peer_sdk, &peer_im),
                    )
                    .await;
                })
                .await;
                println!("PLATFORM_PUSH_LIFECYCLE_PASS backend={store:?} hosts=2 rotations=1 logged_out=2");
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            if matches!(bound_app, Some(BoundAppCase::GatewayShutdown)) {
                use sha2::{Digest, Sha256};

                let token_hash = Sha256::digest(runtime.client().resume_token().unwrap()).into();
                assert!(!saved_resume_token(&mut seed, &token_hash));
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                wait_for_readiness_event(&mut events, Connection::Offline, Im::Recovering).await;
                assert!(
                    protocol
                        .drain_socket_cleanup(std::time::Duration::from_secs(3))
                        .await
                );
                assert!(saved_resume_token(&mut seed, &token_hash));
                sdk.unbind_app(&miniapp_id, true).await.unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            if let Some(link) = &interrupted_link {
                use mp_sdk_core::bridge::BridgeEvent;

                let ticket = plan.ticket.as_deref().unwrap();
                let request = serde_json::json!({"__mp":{
                    "v":1, "appId":miniapp_id, "ticket":ticket, "rid":Uuid::now_v7(),
                }})
                .to_string();
                let watch = sdk
                    .bridge_invoke("MPUpdate", "MPUpdate.watch", &request, Some(&miniapp_id))
                    .unwrap();
                let sub = watch["sub"].as_str().unwrap();
                let mut bridge = sdk
                    .bridge_subscribe("MPUpdate", ticket, Some(&miniapp_id))
                    .unwrap();
                let mut seq = 0;
                wait_for_bridge_readiness(
                    &mut bridge,
                    sub,
                    &mut seq,
                    Connection::Online,
                    Im::CaughtUp,
                )
                .await;
                assert_eq!(seq, 1);
                let (peer_sdk, peer_bound) = bind_im_peer(
                    peer.unwrap(),
                    &origin,
                    &app_ref,
                    &miniapp_id,
                    keys.path().join("peer-sdk"),
                )
                .await;
                let recovery = verify_bound_app_messages(
                    &protocol,
                    &peer_bound,
                    &bound,
                    &sdk,
                    Some((link, &mut seed)),
                );
                let events = async {
                    wait_for_bridge_readiness(
                        &mut bridge,
                        sub,
                        &mut seq,
                        Connection::Offline,
                        Im::Recovering,
                    )
                    .await;
                    wait_for_bridge_readiness(
                        &mut bridge,
                        sub,
                        &mut seq,
                        Connection::Online,
                        Im::CaughtUp,
                    )
                    .await;
                };
                tokio::join!(recovery, events);
                sdk.unbind_app(&miniapp_id, true).await.unwrap();
                assert_eq!(
                    bridge.next().await,
                    Some(BridgeEvent::End { sub: sub.into() })
                );
                assert_eq!(bridge.next().await, None);
                peer_sdk.unbind_app(&miniapp_id, true).await.unwrap();
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            if let Some(BoundAppCase::Readiness {
                observation_secs,
                credential_ttl_secs,
            }) = bound_app
            {
                observe_bound_im_readiness(
                    &bound,
                    &im,
                    &mut events,
                    opening_started,
                    observation_secs,
                    credential_ttl_secs,
                )
                .await;
                sdk.unbind_app(&miniapp_id, true).await.unwrap();
                assert_eq!(events.next().await.unwrap_err().error_code(), 9010);
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while runtime.connection_state().await
                        != mp_sdk_core::transport_manager::TransportState::Disconnected
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("unbind must close the observed IM channel");
                gateway.stop(false).await;
                gateway_task.await.unwrap().unwrap();
                socket_server.stop().await;
                http_handle.stop(false).await;
                http_task.await.unwrap().unwrap();
                return;
            }
            let client = runtime.client();
            let channel = client.session_handle().unwrap();
            let other = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
            let other_digest = hex::encode(other.hash());
            let other_until = now + Duration::minutes(10);
            seed.batch_execute(&format!(
                "INSERT INTO mp_auth.oauth_client(tenant_id, miniapp_id, environment, client_id)
                 VALUES ('{tenant}', '{miniapp}', 'production', '{miniapp_id}');
                 INSERT INTO mp_auth.access_token
                   (token_hash, tenant_id, kind, user_id, client_id, scopes, expires_at)
                 VALUES (decode('{other_digest}', 'hex'), '{tenant}', 'user', '{user}',
                         '{miniapp_id}', ARRAY['im.session'], '{other_until}');"
            ))
            .unwrap();
            let other = provider
                .exchange(
                    session.token.expose(),
                    Some(other.expose()),
                    &noise_private,
                    |input| std::future::ready(Ok(device_signer.sign(&input).to_bytes())),
                )
                .await
                .unwrap();
            assert!(other.reauthenticate(&runtime).await.is_err());
            assert!(Arc::ptr_eq(
                &channel.session,
                &client.session_handle().unwrap().session
            ));
            let mut renewed = im.subscribe_renewals();
            let tokens = bound.token_provider(&["im.session"]).unwrap();
            let prior = tokens.current().await.unwrap();
            let next = tokens.refresh_expired(&prior).await.unwrap();
            assert!(prior.access_token() != next.access_token());
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                renewed.wait_for(Option::is_some),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(Arc::ptr_eq(
                &channel.session,
                &client.session_handle().unwrap().session
            ));
            let accessed = diesel::sql_query(format!(
                "SELECT count(*) AS total FROM mp_auth.access_token WHERE tenant_id = '{tenant}'
                   AND origin_code_id IS NOT NULL AND im_session_id IS NOT NULL"
            ))
            .get_result::<AllocationCount>(&mut seed)
            .unwrap();
            assert_eq!(accessed.total, 2);

            use mp_sdk_core::group_channel_session::{AccountSession, ProtocolClientRpcTransport};
            let (owner, device) = client.authenticated_account_device_refs().unwrap();
            let owner_id: i64 = owner.strip_prefix("acct_").unwrap().parse().unwrap();
            let device_id: i64 = device.strip_prefix("dev_").unwrap().parse().unwrap();
            let push_account = AccountSession::with_transport(
                owner_id,
                Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
            );
            let push_token = format!("fixture-platform-push-{}", Uuid::new_v4());
            let registration = push_account
                .account_register_device(im_protocol::protocol::AccountRegisterDeviceRequest {
                    token_type: 2,
                    token: push_token,
                    ..Default::default()
                })
                .await
                .expect("active rotated platform OAuth session can register its own device token");
            assert!(registration.result);
            assert!(registration.endpoint_version.unwrap() > 0);
            let device_owners = |database: &mut PgConnection| {
                diesel::sql_query(format!(
                    "SELECT count(*) AS total FROM ab_im.device_token_endpoint_owners
                     WHERE tenant_id = '{tenant}' AND app_id = {app_id}
                       AND user_id = {owner_id} AND device_id = {device_id}"
                ))
                .get_result::<AllocationCount>(database)
                .unwrap()
                .total
            };
            assert_eq!(device_owners(&mut seed), 1);
            let recovery = protocol.device_token_registration_recovery(
                Arc::new(
                    mp_server::repository::diesel_impl::DieselDeviceTokenEndpointRepository::new(
                        gateway_pool.clone(),
                    ),
                ),
                Arc::new(
                    mp_server::repository::diesel_impl::DieselAuthRefreshSessionRepository::new(
                        gateway_pool.clone(),
                    ),
                ),
                Ok(None),
            );
            assert_eq!(recovery.dispatch_due(Utc::now(), 10).await.unwrap(), 1);
            assert_eq!(
                device_owners(&mut seed),
                1,
                "registration recovery must preserve an active platform device owner"
            );
            let removal = push_account
                .account_unregister_device(im_protocol::protocol::AccountUnregisterDeviceRequest {
                    unregister_current_device: true,
                    ..Default::default()
                })
                .await
                .expect("platform OAuth session can remove its current device registration");
            assert!(removal.result);
            assert_eq!(device_owners(&mut seed), 0);

            let (peer_sdk, peer_bound) = bind_im_peer(
                peer.unwrap(),
                &origin,
                &app_ref,
                &miniapp_id,
                keys.path().join("peer-sdk"),
            )
            .await;
            verify_bound_app_messages(&protocol, &bound, &peer_bound, &peer_sdk, None).await;
            verify_bound_app_outbox(&protocol, &bound, &peer_bound).await;
            let sender_receipt = bound
                .token_provider(&["im.session"])
                .unwrap()
                .current()
                .await
                .unwrap();
            let ffi_signer = Arc::new(RenewalSigner {
                key: device_signer.clone(),
                attempts: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                transient_first: false,
            });
            let ffi_origin = origin.clone();
            let ffi_app = app_ref.clone();
            let ffi_device = sender_receipt.device_session().token().to_owned();
            let ffi_access = sender_receipt.access_token().to_owned();
            verify_native_host_outbox(
                || {
                    let (origin, app, device, access, signer) = (
                        ffi_origin.clone(),
                        ffi_app.clone(),
                        ffi_device.clone(),
                        ffi_access.clone(),
                        ffi_signer.clone(),
                    );
                    tokio::spawn(async move {
                        mp_sdk_ffi::ImClient::from_platform_with_encryption(
                            origin,
                            app,
                            device,
                            Some(access),
                            noise_private.to_vec(),
                            signer,
                            mp_sdk_ffi::ImEncryption::Plain,
                        )
                        .await
                    })
                },
                &bound,
                &peer_bound,
                keys.path()
                    .join("native-host-sdk")
                    .to_str()
                    .unwrap()
                    .to_owned(),
                &mut seed,
            )
            .await;

            if let Some(dart) = std::env::var_os("MP_TEST_NATIVE_IM_DART") {
                verify_dart_platform_push(
                    dart,
                    serde_json::json!({
                        "authOrigin": origin,
                        "wireAppRef": app_ref,
                        "deviceSession": sender_receipt.device_session().token(),
                        "appAccessToken": sender_receipt.access_token(),
                        "noisePrivateKey": base64::Engine::encode(
                            &base64::engine::general_purpose::STANDARD, noise_private
                        ),
                    }),
                    &device_signer,
                    &device_owners,
                    &mut seed,
                )
                .await;
            }

            runtime.disconnect().await.unwrap();
            wait_for_readiness_event(&mut events, Connection::Offline, Im::Recovering).await;
            let replacement = bound.im().await.unwrap();
            let runtime = replacement.runtime().unwrap().clone();
            wait_for_readiness_event(&mut events, Connection::Online, Im::CaughtUp).await;
            let wait_for_unbind = async {
                let error = tokio::time::timeout(std::time::Duration::from_secs(3), events.next())
                    .await
                    .expect("unbind wakes the application readiness subscriber")
                    .unwrap_err();
                assert_eq!(error.error_code(), 9010);
            };
            let (unbind, ()) = tokio::join!(sdk.unbind_app(&miniapp_id, true), wait_for_unbind);
            unbind.unwrap();
            assert_eq!(im.runtime().err().unwrap().error_code(), 9010);
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while runtime.connection_state().await
                    != mp_sdk_core::transport_manager::TransportState::Disconnected
                {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            use mp_sdk_core::PushTokenProvider;
            let next_ticket = sdk
                .prepare_launch(&miniapp_id)
                .await
                .unwrap()
                .ticket
                .unwrap();
            let exiting = sdk
                .bind_app(
                    &miniapp_id,
                    mp_sdk_core::app_session::BindOptions {
                        launch_ticket: &next_ticket,
                        host_user_token: Some(host_token.token.expose()),
                    },
                )
                .await
                .unwrap();
            let exiting_im = exiting.im().await.unwrap();
            let peer_im = peer_bound.im().await.unwrap();
            let (peer_account, peer_device) = peer_im
                .runtime()
                .unwrap()
                .client()
                .authenticated_account_device_refs()
                .unwrap();
            let peer_account: i64 = peer_account.strip_prefix("acct_").unwrap().parse().unwrap();
            let peer_device: i64 = peer_device.strip_prefix("dev_").unwrap().parse().unwrap();
            let peer_owners = |database: &mut PgConnection| {
                diesel::sql_query(format!(
                    "SELECT count(*) AS total FROM ab_im.device_token_endpoint_owners
                     WHERE tenant_id = '{tenant}' AND app_id = {app_id}
                       AND user_id = {peer_account} AND device_id = {peer_device}"
                ))
                .get_result::<AllocationCount>(database)
                .unwrap()
                .total
            };
            exiting_im
                .register_push_token(PushTokenProvider::Fcm, format!("exit-{}", Uuid::new_v4()))
                .await
                .unwrap();
            peer_im
                .register_push_token(PushTokenProvider::Fcm, format!("peer-{}", Uuid::new_v4()))
                .await
                .unwrap();
            assert_eq!(device_owners(&mut seed), 1);
            assert_eq!(peer_owners(&mut seed), 1);
            let token_provider = exiting.token_provider(&["im.session"]).unwrap();
            let exiting_grant = token_provider.current().await.unwrap();
            exiting_im.runtime().unwrap().disconnect().await.unwrap();
            sdk.on_host_logout().await.unwrap();
            assert_eq!(device_owners(&mut seed), 0);
            assert_eq!(peer_owners(&mut seed), 1);
            assert_eq!(
                sdk.readiness().account,
                mp_sdk_core::readiness::AccountState::Unbound
            );
            assert_eq!(exiting.user_ref().unwrap_err().error_code(), 9010);
            assert_eq!(
                token_provider.current().await.err().unwrap().error_code(),
                9010
            );
            assert_eq!(
                sdk.verify_launch_ticket(&next_ticket, &miniapp_id)
                    .unwrap_err()
                    .error_code(),
                1302
            );
            assert_eq!(
                exiting_im
                    .register_push_token(PushTokenProvider::Fcm, "after-exit".into())
                    .await
                    .unwrap_err()
                    .error_code(),
                9010
            );
            assert!(peer_im.runtime().is_ok());
            sdk.on_host_logout().await.unwrap();

            let signed_before_rebind = bound_signer.signatures();
            let relaunch = sdk
                .prepare_launch(&miniapp_id)
                .await
                .unwrap()
                .ticket
                .unwrap();
            let returned = sdk
                .bind_app(
                    &miniapp_id,
                    mp_sdk_core::app_session::BindOptions {
                        launch_ticket: &relaunch,
                        host_user_token: Some(host_token.token.expose()),
                    },
                )
                .await
                .unwrap();
            let returned_grant = returned
                .token_provider(&["im.session"])
                .unwrap()
                .current()
                .await
                .unwrap();
            assert_eq!(
                bound_signer.signatures(),
                signed_before_rebind + 1,
                "rebinding after logout must sign a device challenge"
            );
            assert!(
                returned_grant.access_token() != exiting_grant.access_token(),
                "a new binding must obtain a new application OAuth grant"
            );
            peer_sdk.unbind_app(&miniapp_id, false).await.unwrap();
            assert!(!peer_bound
                .namespace()
                .file_dir(peer_sdk.storage_root())
                .exists());
            gateway.stop(false).await;
            gateway_task.await.unwrap().unwrap();
            assert!(
                sdk.on_host_logout().await.is_err(),
                "report unavailable remote cleanup"
            );
            assert_eq!(returned.user_ref().unwrap_err().error_code(), 9010);
            assert_eq!(
                sdk.readiness().account,
                mp_sdk_core::readiness::AccountState::Unbound
            );

            assert_eq!(peer_owners(&mut seed), 1);
            assert!(
                HostSessionRepository::revoke(&mut auth, scope, "sample-alice", Utc::now())
                    .unwrap()
            );
            assert!(recovery.dispatch_due(Utc::now(), 50).await.unwrap() > 0);
            assert_eq!(
                peer_owners(&mut seed),
                0,
                "recovery must clear a pending platform endpoint after host revocation"
            );
            socket_server.stop().await;
            http_handle.stop(false).await;
            http_task.await.unwrap().unwrap();
            return;
        }
        use std::sync::atomic::{AtomicUsize, Ordering};
        let signatures = Arc::new(AtomicUsize::new(0));
        let (runtime, mut renewals) = provider
            .connect(
                &app_ref,
                session.token.expose().to_owned(),
                access.as_ref().map(|token| token.expose().to_owned()),
                noise_private,
                RenewalSigner {
                    key: device_signer.clone(),
                    attempts: signatures.clone(),
                    transient_first: false,
                },
            )
            .await
            .unwrap();
        let client = runtime.client();
        assert_eq!(runtime.app_id().unwrap(), app_id);
        assert_eq!(
            client.get_connection_state(),
            im_protocol::client::ConnectionState::Authenticated
        );
        let initial_channel = client.session_handle().unwrap();
        let expiry = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            renewals.wait_for(Option::is_some),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(expiry.is_some_and(|value| value > Utc::now().timestamp_micros()));
        drop(expiry);
        assert!(Arc::ptr_eq(
            &initial_channel.session,
            &client.session_handle().unwrap().session
        ));
        assert_eq!(signatures.load(Ordering::SeqCst), 2);
        runtime.disconnect().await.unwrap();
        let ffi_signatures = Arc::new(AtomicUsize::new(0));
        let ffi_signer = Arc::new(RenewalSigner {
            key: device_signer,
            attempts: ffi_signatures.clone(),
            transient_first: false,
        });
        let ffi_device_session = session.token.expose().to_owned();
        let ffi_access_token = access.as_ref().map(|token| token.expose().to_owned());
        let ffi = mp_sdk_ffi::ImClient::from_platform(
            origin,
            app_ref,
            ffi_device_session,
            ffi_access_token,
            noise_private.to_vec(),
            ffi_signer,
        )
        .await
        .unwrap();
        assert_eq!(ffi_signatures.load(Ordering::SeqCst), 1);
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            while ffi_signatures.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        drop(ffi);
        gateway.stop(false).await;
        gateway_task.await.unwrap().unwrap();
        socket_server.stop().await;
        http_handle.stop(false).await;
        http_task.await.unwrap().unwrap();
        return;
    }
    if soak {
        use std::{
            sync::atomic::{AtomicUsize, Ordering},
            time::Duration as RealDuration,
        };

        let started = std::time::Instant::now();
        let initial = exchange().await.unwrap();
        assert_eq!(initial.refresh_after(), RealDuration::from_secs(780));
        let runtime = ProtocolClientRuntime::connect_with_client_config(
            TransportConfig {
                server_url: socket_server.url("/ws").replacen("http://", "ws://", 1),
                preferred_transport: Some(TransportType::WebSocket),
                ..Default::default()
            },
            im_protocol::client::ClientConfig {
                wire: Some(initial.wire_client_config(&app_ref)),
                pong_timeout: RealDuration::from_secs(3),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        runtime.set_app_id(app_id).unwrap();
        let client = runtime.client();
        client.start().await.unwrap();
        let channel = client.session_handle().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let mut renewals = provider
            .start_renewal(
                &runtime,
                initial,
                session.token.expose().to_owned(),
                None,
                RenewalSigner {
                    key: device_signer,
                    attempts: attempts.clone(),
                    transient_first: false,
                },
            )
            .unwrap();
        let mut cadence = tokio::time::interval(RealDuration::from_secs(5));
        cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let deadline = tokio::time::Instant::now() + RealDuration::from_secs(20 * 60);
        let mut confirmed_expiry = None;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                _ = cadence.tick() => {
                    assert_eq!(client.get_connection_state(), im_protocol::client::ConnectionState::Authenticated);
                    assert!(Arc::ptr_eq(&channel.session, &client.session_handle().unwrap().session));
                    assert!(!client.is_pong_timeout(), "Wire2 heartbeat was not answered");
                    client.send_ping().await.unwrap();
                }
                changed = renewals.changed() => {
                    changed.expect("automatic renewal stopped during the soak");
                    assert!(started.elapsed() >= RealDuration::from_secs(779));
                    confirmed_expiry = *renewals.borrow_and_update();
                }
            }
        }
        assert_eq!(
            client.get_connection_state(),
            im_protocol::client::ConnectionState::Authenticated
        );
        assert!(confirmed_expiry.is_some_and(|expiry| expiry > Utc::now().timestamp_micros()));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        runtime.disconnect().await.unwrap();
        socket_server.stop().await;
        http_handle.stop(false).await;
        http_task.await.unwrap().unwrap();
        return;
    }
    let request_with = |bearer: &str, access: Option<&OpaqueToken>| {
        let digest = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, bearer).unwrap();
        let input = mp_kernel::im_device_proof::signing_input(&digest, &noise_public);
        let request = test::TestRequest::post().uri("/oauth2/im:credentials");
        let request = if let Some(access) = access {
            request
                .insert_header((header::AUTHORIZATION, format!("Bearer {}", access.expose())))
                .insert_header(("X-Device-Session", bearer))
        } else {
            request.insert_header((header::AUTHORIZATION, format!("Device {bearer}")))
        };
        request
            .insert_header(("X-Wire2-Device-Key", hex::encode(noise_public)))
            .insert_header((
                "X-Wire2-Device-Proof",
                hex::encode(device_signer.sign(&input).to_bytes()),
            ))
            .set_json(serde_json::json!({}))
            .to_request()
    };
    let request = |bearer: &str| request_with(bearer, access.as_ref());
    let denied = test::call_service(&app, request(guest.token.expose())).await;
    assert_eq!(denied.status().as_u16(), 403);
    let denied: serde_json::Value = test::read_body_json(denied).await;
    assert_eq!(denied["code"], 3801);
    assert_eq!(denied["details"]["reason"], "account_not_bound");

    let without_proof = test::TestRequest::post()
        .uri("/oauth2/im:credentials")
        .insert_header((
            header::AUTHORIZATION,
            format!("Device {}", session.token.expose()),
        ))
        .set_json(serde_json::json!({}))
        .to_request();
    let invalid = test::call_service(&app, without_proof).await;
    assert_eq!(invalid.status().as_u16(), 400);
    let invalid: serde_json::Value = test::read_body_json(invalid).await;
    assert_eq!(invalid["details"]["reason"], "device_proof_invalid");

    if let Some(access) = &access {
        let narrow =
            seed_im_oauth_access(&mut seed, tenant, user, false, now + Duration::seconds(900));
        let narrowed =
            test::call_service(&app, request_with(session.token.expose(), Some(&narrow))).await;
        assert_eq!(narrowed.status().as_u16(), 403);
        let narrowed: serde_json::Value = test::read_body_json(narrowed).await;
        assert_eq!(narrowed["code"], 3801);
        assert_eq!(narrowed["details"]["reason"], "scope_required");

        let other_user = Uuid::now_v7();
        let unrelated = seed_im_oauth_access(
            &mut seed,
            tenant,
            other_user,
            true,
            now + Duration::seconds(900),
        );
        let unrelated =
            test::call_service(&app, request_with(session.token.expose(), Some(&unrelated))).await;
        assert_eq!(unrelated.status().as_u16(), 401);

        seed.batch_execute(&format!(
            "UPDATE mp_release.miniapp_host_binding SET state = 'revoked' WHERE miniapp_id = '{miniapp}';"
        )).unwrap();
        let denied =
            test::call_service(&app, request_with(session.token.expose(), Some(access))).await;
        assert_eq!(denied.status().as_u16(), 401);
        let denied: serde_json::Value = test::read_body_json(denied).await;
        assert_eq!(denied["code"], 3414);

        let count = diesel::sql_query(
            "SELECT (SELECT count(*) FROM mp_im.user_map)
                 + (SELECT count(*) FROM mp_auth.access_token WHERE im_session_id IS NOT NULL)
                 + (SELECT count(*) FROM mp_auth.device_session WHERE im_session_id IS NOT NULL) AS total",
        )
        .get_result::<AllocationCount>(&mut seed)
        .unwrap();
        assert_eq!(count.total, 0);
        seed.batch_execute(&format!(
            "UPDATE mp_release.miniapp_host_binding SET state = 'approved' WHERE miniapp_id = '{miniapp}';"
        )).unwrap();
    }

    let mut wrong_proof = request(session.token.expose());
    wrong_proof.headers_mut().insert(
        header::HeaderName::from_static("x-wire2-device-proof"),
        header::HeaderValue::from_str(&hex::encode([0x80; 64])).unwrap(),
    );
    let invalid = test::call_service(&app, wrong_proof).await;
    assert_eq!(invalid.status().as_u16(), 400);
    let invalid: serde_json::Value = test::read_body_json(invalid).await;
    assert_eq!(invalid["code"], 3411);
    assert_eq!(invalid["details"]["reason"], "device_proof_invalid");

    let response = test::call_service(&app, request(session.token.expose())).await;
    let status = response.status().as_u16();
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let response: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(status, 200, "{}", response["error_key"]);
    let response = &response["data"];
    assert_eq!(response["endpoint"], "wss://im.example.test/ws");
    assert_eq!(response["server_static_key"], hex::encode(pinned.public));
    assert_eq!(response["wire_major"], "2");
    assert_eq!(response["im_app_id"], app_id.to_string());
    assert_eq!(response["expires_in"], 900);

    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_audience(&["mp-im"]);
    let read_jwt = |data: &serde_json::Value| {
        decode::<serde_json::Value>(
            data["protocol_token"].as_str().unwrap(),
            &DecodingKey::from_secret(&secret),
            &validation,
        )
        .unwrap()
        .claims
    };
    let claims = read_jwt(response);
    assert_eq!(claims.get("device_auth_session_id").is_some(), user_access);
    if user_access {
        assert_ne!(claims["device_auth_session_id"], claims["auth_session_id"]);
    }
    assert_eq!(claims["aud"], "mp-im");
    assert_eq!(
        claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
        900
    );
    assert_eq!(claims["sub"], response["im_user_id"]);
    assert_eq!(claims["tenant_id"], tenant.to_string());
    assert_eq!(claims["device_key_id"], device.to_string());
    assert_eq!(
        claims["device_id"].as_i64().unwrap().to_string(),
        response["im_device_id"]
    );
    assert!(!claims.to_string().contains("token_hash"));
    let jwt = response["protocol_token"].as_str().unwrap();
    let handshake = ClientHandshakeConfig {
        server_key: pinned,
        app_ref: app_ref.to_owned(),
        client_build: "platform-credential-test".to_owned(),
        transport: TransportKind::Wss,
        client_static_private: noise_private,
        offer: ClientOffer {
            capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
            ..Default::default()
        },
        rekey: Default::default(),
    };
    if demo_user.is_none() && wss.is_none() {
        let authority_clock = clock.clone();
        let authority = mp_im::protocol::platform_auth::PlatformSessionAuthenticator::new(
            gateway_pool.clone(),
            &secret,
            move || authority_clock.now(),
        );
        assert_independent_gateway_resume(
            &gateway_pool,
            &authority,
            Wire2EnvelopeHost {
                app_ref: app_ref.clone(),
                app_id,
                tenant_id: tenant,
            },
            handshake.clone(),
            jwt,
        )
        .await;
        #[cfg(feature = "redis-cache")]
        if let Some(binary) = use_standalone {
            // The process uses the real clock and must see the fixture's session start time.
            if let Ok(until_issued) = (now - Utc::now()).to_std() {
                tokio::time::sleep(until_issued).await;
            }
            Box::pin(standalone_process::verify(
                binary,
                &format!("{url}&options=-c%20role%3Dab_im_app"),
                &secret,
                &app_ref,
                app_id,
                tenant,
                handshake.clone(),
                jwt,
            ))
            .await;
        }
    }
    let connect = || awc::Client::new().ws(socket_server.url("/ws")).connect();
    let auth_payload = |token: &str| ClientAuth {
        access_token: token.to_owned(),
        ..Default::default()
    };
    let held_connections: Vec<_> = (0..gateway_pool.max_size())
        .map(|_| gateway_pool.get().unwrap())
        .collect();
    let (_, mut unavailable_socket) = connect().await.unwrap();
    let (status, denied, _) = wire2_socket::open_wire_with_state(
        &mut unavailable_socket,
        handshake.clone(),
        auth_payload(jwt),
    )
    .await;
    assert_eq!(status, session_state::PENDING_AUTH);
    let error = denied.reason.unwrap();
    assert_eq!(error.code, wire2::control::error_code::UNAVAILABLE);
    assert!(error.retryable);
    assert_eq!(error.retry_after_ms, 1_000);
    drop(unavailable_socket);
    drop(held_connections);

    let (_, mut wrong_socket) = connect().await.unwrap();
    let mut wrong_handshake = handshake.clone();
    wrong_handshake.client_static_private = [0x21; 32];
    let (status, denied, _) =
        wire2_socket::open_wire_with_state(&mut wrong_socket, wrong_handshake, auth_payload(jwt))
            .await;
    assert_eq!(status, session_state::PENDING_AUTH);
    assert_eq!(denied.reason.unwrap().safe_message, "DEVICE_KEY_MISMATCH");
    drop(wrong_socket);

    let (_, mut wrong_app_socket) = connect().await.unwrap();
    let mut wrong_app_handshake = handshake.clone();
    wrong_app_handshake.app_ref = "unexpected-app".to_owned();
    let (status, denied, _) = wire2_socket::open_wire_with_state(
        &mut wrong_app_socket,
        wrong_app_handshake,
        auth_payload(jwt),
    )
    .await;
    assert_eq!(status, session_state::PENDING_AUTH);
    assert_eq!(denied.reason.unwrap().safe_message, "CREDENTIALS_REJECTED");
    drop(wrong_app_socket);

    let credentials = exchange().await.unwrap();
    assert_eq!(credentials.app_id, app_id);
    assert_eq!(credentials.user_id.to_string(), response["im_user_id"]);
    assert_eq!(credentials.device_id.to_string(), response["im_device_id"]);
    assert_eq!(credentials.endpoint.as_str(), "wss://im.example.test/ws");
    assert!(credentials.device_certificate.is_some());
    assert_eq!(credentials.refresh_after().as_secs(), 780);
    let sdk_wire = credentials.wire_client_config(&app_ref);
    let (sdk_handshake, sdk_auth) = sdk_wire.handshake_config(sdk_wire.static_private_key.unwrap());
    let (_, mut socket) = connect().await.unwrap();
    let (status, session_state_body, channel) =
        wire2_socket::open_wire_with_state(&mut socket, sdk_handshake, sdk_auth).await;
    assert_eq!(
        status,
        session_state::AUTHENTICATED,
        "{:?}",
        session_state_body.reason
    );
    assert_eq!(
        session_state_body.device_ref,
        wire2::auth::device_ref(response["im_device_id"].as_str().unwrap().parse().unwrap())
    );
    let certificate =
        SignedDeviceCertificate::decode(response["device_certificate"].as_str().unwrap()).unwrap();
    certificate_key
        .verify_strict(
            &certificate.payload.signing_input(),
            &Signature::from_bytes(&certificate.signature),
        )
        .unwrap();
    assert_eq!(
        certificate.payload.claims().user_ref,
        PublicIdKind::EndUser.encode(user.as_u128())
    );
    seed.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_settings (tenant_id, auth_policy) VALUES ('{tenant}', '{{\"disabled_scopes\":[\"p2p\"]}}');"
    )).unwrap();
    let repeated = test::call_service(&app, request(session.token.expose())).await;
    assert_eq!(repeated.status().as_u16(), 200);
    let repeated: serde_json::Value = test::read_body_json(repeated).await;
    let repeated = &repeated["data"];
    assert!(repeated.get("device_certificate").is_none());
    for field in ["im_app_id", "im_user_id", "im_device_id"] {
        assert_eq!(response[field], repeated[field]);
    }
    let refreshed = exchange().await.unwrap();
    assert!(refreshed.device_certificate.is_none());
    assert_eq!(
        (refreshed.app_id, refreshed.user_id, refreshed.device_id),
        (
            credentials.app_id,
            credentials.user_id,
            credentials.device_id
        ),
    );
    let refreshed_wire = refreshed.wire_client_config(&app_ref);
    let refreshed_token = refreshed_wire.access_token.as_deref().unwrap();
    let repeated_claims = read_jwt(repeated);
    assert_eq!(
        claims["auth_session_id"],
        repeated_claims["auth_session_id"]
    );
    assert_ne!(claims["jti"], repeated_claims["jti"]);

    let refresh = wire2::auth::authenticate_request_message(
        902,
        refreshed_token,
        &session_state_body.device_ref,
        5_000,
    );
    for frame in channel.seal(&refresh).unwrap() {
        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
    }
    let refreshed_resume = loop {
        let step = channel
            .open(&wire2_socket::read_binary(&mut socket).await)
            .unwrap();
        for frame in step.outbound {
            socket.send(WsMessage::Binary(frame.into())).await.unwrap();
        }
        if let Some((state, body)) = step
            .messages
            .iter()
            .find_map(wire2::auth::decode_session_state)
        {
            assert_eq!(state, session_state::AUTHENTICATED);
            break body.resume_token;
        }
    };
    assert_ne!(refreshed_resume, session_state_body.resume_token);
    socket.send(WsMessage::Close(None)).await.unwrap();
    drop(socket);
    let session_reference: Uuid = claims["auth_session_id"].as_str().unwrap().parse().unwrap();
    wait_for_platform_resume(&mut seed, session_reference).await;
    let held_connections: Vec<_> = (0..gateway_pool.max_size())
        .map(|_| gateway_pool.get().unwrap())
        .collect();
    let (_, mut unavailable_resume) = connect().await.unwrap();
    let (status, denied, _) = wire2_socket::open_wire_with_state(
        &mut unavailable_resume,
        handshake.clone(),
        ClientAuth {
            resume_token: refreshed_resume.clone(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::RESUME_REJECTED);
    let error = denied.reason.unwrap();
    assert_eq!(error.code, wire2::control::error_code::UNAVAILABLE);
    assert!(error.retryable);
    assert_eq!(error.retry_after_ms, 1_000);
    drop(unavailable_resume);
    drop(held_connections);

    let (_, mut resumed_socket) = connect().await.unwrap();
    let (status, resumed_body, _) = wire2_socket::open_wire_with_state(
        &mut resumed_socket,
        handshake.clone(),
        ClientAuth {
            resume_token: refreshed_resume,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::RESUMED, "{:?}", resumed_body.reason);
    resumed_socket.send(WsMessage::Close(None)).await.unwrap();
    drop(resumed_socket);
    wait_for_platform_resume(&mut seed, session_reference).await;

    let mut expired_claims = claims.clone();
    expired_claims["iat"] = (now.timestamp() - 60).into();
    expired_claims["exp"] = (now.timestamp() - 1).into();
    let mut expiring_header = jsonwebtoken::Header::new(Algorithm::HS256);
    expiring_header.typ = Some("mp-im+jwt".to_owned());
    let expired = jsonwebtoken::encode(
        &expiring_header,
        &expired_claims,
        &jsonwebtoken::EncodingKey::from_secret(&secret),
    )
    .unwrap();
    let (_, mut expired_socket) = connect().await.unwrap();
    let (status, denied, _) = wire2_socket::open_wire_with_state(
        &mut expired_socket,
        handshake.clone(),
        auth_payload(&expired),
    )
    .await;
    assert_eq!(status, session_state::PENDING_AUTH);
    assert_eq!(denied.reason.unwrap().safe_message, "CREDENTIALS_REJECTED");
    let close = tokio::time::timeout(std::time::Duration::from_secs(2), expired_socket.next())
        .await
        .expect("the expired credential closes the transport")
        .expect("the peer sent a WebSocket close")
        .unwrap();
    assert!(matches!(close, awc::ws::Frame::Close(Some(reason))
        if reason.code == awc::ws::CloseCode::Policy));
    drop(expired_socket);

    let host_expiry = now + Duration::seconds(if demo_user.is_some() { 121 } else { 45 });
    seed.batch_execute(&format!(
        "UPDATE mp_dist.host_session SET expires_at = '{host_expiry}'
         WHERE tenant_id = '{tenant}' AND user_id = '{user}';"
    ))
    .unwrap();
    let expires_at = if let Some(access) = &access {
        let expires_at = now + Duration::seconds(if demo_user.is_some() { 121 } else { 30 });
        let digest = hex::encode(access.hash());
        seed.batch_execute(&format!(
            "UPDATE mp_auth.access_token SET expires_at = '{expires_at}'
             WHERE token_hash = decode('{digest}', 'hex');"
        ))
        .unwrap();
        expires_at
    } else {
        host_expiry
    };
    let short = test::call_service(&app, request(session.token.expose())).await;
    assert_eq!(short.status().as_u16(), 200);
    let short: serde_json::Value = test::read_body_json(short).await;
    assert_eq!(
        short["data"]["expires_in"],
        (expires_at - now).num_seconds()
    );
    assert_eq!(
        read_jwt(&short["data"])["exp"].as_i64(),
        Some(expires_at.timestamp())
    );
    let credential_request_started = std::time::Instant::now();
    let current = exchange().await.unwrap();
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        TransportConfig {
            server_url: socket_server.url("/ws").replacen("http://", "ws://", 1),
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        },
        im_protocol::client::ClientConfig {
            wire: Some(current.wire_client_config(&app_ref)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    runtime.set_app_id(app_id).unwrap();
    let sdk_client = runtime.client();
    sdk_client.start().await.unwrap();
    let initial_channel = sdk_client.session_handle().unwrap();
    let scheduled_signatures = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let expected_attempts = if user_access { 2 } else { 1 };
    let mut automatic_renewal = if demo_user.is_some() {
        assert_eq!(current.refresh_after().as_secs(), 1);
        let mut renewed = provider
            .start_renewal(
                &runtime,
                current,
                session.token.expose().to_owned(),
                access.as_ref().map(|token| token.expose().to_owned()),
                RenewalSigner {
                    key: device_signer.clone(),
                    attempts: scheduled_signatures.clone(),
                    transient_first: user_access,
                },
            )
            .unwrap();
        assert_eq!(*renewed.borrow(), None);
        let expiry = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            renewed.wait_for(Option::is_some),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(*expiry, Some(expires_at.timestamp_micros()));
        assert!(
            credential_request_started.elapsed()
                >= std::time::Duration::from_millis(if user_access { 1900 } else { 900 })
        );
        drop(expiry);
        assert_eq!(
            scheduled_signatures.load(std::sync::atomic::Ordering::SeqCst),
            expected_attempts
        );
        Some(renewed)
    } else {
        runtime.start_receive_loop();
        None
    };
    assert!(matches!(
        sdk_client.reauthenticate("invalid-credential").await,
        Err(im_protocol::ProtocolError::RpcError { .. })
    ));
    let mut renewed = exchange().await.unwrap();
    let expected_device = renewed.device_id;
    renewed.device_id = 0;
    assert!(matches!(
        renewed.reauthenticate(&runtime).await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Auth(_),
            ..
        })
    ));
    renewed.device_id = expected_device;
    assert_eq!(
        renewed.reauthenticate(&runtime).await.unwrap(),
        expires_at.timestamp_micros(),
    );
    assert!(Arc::ptr_eq(
        &initial_channel.session,
        &sdk_client.session_handle().unwrap().session,
    ));
    assert_eq!(
        sdk_client.get_connection_state(),
        im_protocol::client::ConnectionState::Authenticated,
    );
    runtime.disconnect().await.unwrap();
    if let Some(renewal) = automatic_renewal.as_mut() {
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), renewal.changed())
                .await
                .unwrap()
                .is_err()
        );
        assert_eq!(
            scheduled_signatures.load(std::sync::atomic::Ordering::SeqCst),
            expected_attempts
        );
    }
    if let Some(access) = &access {
        let digest = hex::encode(access.hash());
        seed.batch_execute(&format!(
            "UPDATE mp_auth.access_token SET revoked_at = '{now}'
             WHERE token_hash = decode('{digest}', 'hex');"
        ))
        .unwrap();
    } else {
        seed.batch_execute(&format!(
            "UPDATE mp_auth.device_session SET revoked_at = '{now}'
             WHERE tenant_id = '{tenant}' AND device_key_id = '{device}' AND user_id = '{user}';"
        ))
        .unwrap();
    }
    let revoked = test::call_service(&app, request(session.token.expose())).await;
    assert_eq!(revoked.status().as_u16(), 401);
    let revoked: serde_json::Value = test::read_body_json(revoked).await;
    assert_eq!(revoked["code"], 3414);

    let (_, mut revoked_initial) = connect().await.unwrap();
    let (status, denied, _) = wire2_socket::open_wire_with_state(
        &mut revoked_initial,
        handshake.clone(),
        auth_payload(jwt),
    )
    .await;
    assert_eq!(status, session_state::PENDING_AUTH);
    assert_eq!(denied.reason.unwrap().safe_message, "CREDENTIALS_REJECTED");
    drop(revoked_initial);

    let (_, mut revoked_socket) = connect().await.unwrap();
    let (status, denied, _) = wire2_socket::open_wire_with_state(
        &mut revoked_socket,
        handshake,
        ClientAuth {
            resume_token: resumed_body.resume_token,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(status, session_state::RESUME_REJECTED);
    assert_eq!(denied.reason.unwrap().safe_message, "RESUME_TOKEN_UNKNOWN");
    drop(revoked_socket);
    socket_server.stop().await;
    http_handle.stop(false).await;
    http_task.await.unwrap().unwrap();
}

#[derive(QueryableByName)]
struct AllocationCount {
    #[diesel(sql_type = BigInt)]
    total: i64,
}

/// Waits for a serialized application readiness notification without polling the snapshot.
async fn wait_for_readiness_event(
    events: &mut mp_sdk_core::readiness::ReadinessSubscription,
    connection: mp_sdk_core::readiness::ConnectionState,
    im: mp_sdk_core::readiness::ImState,
) -> mp_sdk_core::readiness::ReadinessVector {
    use mp_sdk_core::readiness::ReadinessEvent;

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let event = events.next().await.unwrap();
            assert_eq!(serde_json::to_value(&event).unwrap()["kind"], "readiness");
            let ReadinessEvent::Readiness { vector } = event;
            if (vector.connection, vector.im) == (connection, im) {
                return vector;
            }
        }
    })
    .await
    .expect("application subscriber received the expected readiness transition")
}

/// Observes the host bridge frames and enforces each watch's sequence across reconnects.
async fn wait_for_bridge_readiness(
    bridge: &mut mp_sdk_core::bridge::BridgeSubscription,
    sub: &str,
    prior_seq: &mut u64,
    connection: mp_sdk_core::readiness::ConnectionState,
    im: mp_sdk_core::readiness::ImState,
) {
    use mp_sdk_core::{bridge::BridgeEvent, readiness::ReadinessEvent};

    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            let frame = bridge.next().await.expect("bound host bridge stream");
            let BridgeEvent::Event {
                sub: observed,
                seq,
                payload: ReadinessEvent::Readiness { vector },
            } = frame
            else {
                panic!("bridge ended before the expected readiness transition");
            };
            assert_eq!(observed, sub);
            assert_eq!(seq, *prior_seq + 1);
            *prior_seq = seq;
            if (vector.connection, vector.im) == (connection, im) {
                break;
            }
        }
    })
    .await
    .expect("host bridge delivered the requested readiness snapshot");
}

/// A raw TCP relay lets the fixture drop the active TLS connection without an SDK shutdown.
struct InterruptedWssLink {
    endpoint: String,
    interrupt: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl InterruptedWssLink {
    /// Relays both devices and only lets the test interrupt the first connection.
    async fn relay(endpoint: &str) -> Self {
        use tokio::net::{TcpListener, TcpStream};

        let (upstream, path) = endpoint
            .strip_prefix("wss://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("wss://{}/{path}", listener.local_addr().unwrap());
        let upstream = upstream.to_owned();
        let interrupt = tokio_util::sync::CancellationToken::new();
        let mut first_link = Some(interrupt.clone());
        let task = tokio::spawn(async move {
            let mut links = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    join = links.join_next(), if !links.is_empty() => { join.unwrap().unwrap(); }
                    incoming = listener.accept() => {
                        let (mut client, _) = incoming.unwrap();
                        let upstream = upstream.clone();
                        let cut = first_link.take();
                        links.spawn(async move {
                            let mut remote = TcpStream::connect(upstream).await.unwrap();
                            let dropped = async {
                                match cut {
                                    Some(token) => token.cancelled().await,
                                    None => std::future::pending().await,
                                }
                            };
                            tokio::select! {
                                () = dropped => {}
                                _ = tokio::io::copy_bidirectional(&mut client, &mut remote) => {}
                            }
                        });
                    }
                }
            }
        });
        Self {
            endpoint,
            interrupt,
            task,
        }
    }

    /// Records the active resume token and PUSH position before cutting the first socket.
    fn cut(&self, im: &mp_sdk_core::im::app_runtime::AppImSession) -> InterruptedAppSession {
        use sha2::{Digest, Sha256};

        let client = im.runtime().unwrap().client();
        let channel = client.session_handle().unwrap();
        assert!(channel.session.lock().highest_push_seq() > 0);
        let interrupted = InterruptedAppSession {
            token_hash: Sha256::digest(client.resume_token().unwrap()).into(),
            channel,
        };
        self.interrupt.cancel();
        interrupted
    }
}

impl Drop for InterruptedWssLink {
    /// Closes the listener and any open relay when the fixture ends.
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Evidence from the first recipient bearer, captured before the receiving socket closes.
struct InterruptedAppSession {
    token_hash: [u8; 32],
    channel: im_protocol::wire2::SessionHandle,
}

/// Checks whether the real gateway has committed the exact resume token to PostgreSQL.
fn saved_resume_token(conn: &mut PgConnection, token_hash: &[u8; 32]) -> bool {
    #[derive(QueryableByName)]
    struct ResumeExists {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        found: bool,
    }
    diesel::sql_query(
        "SELECT EXISTS (SELECT 1 FROM ab_im.wire2_resume_sessions WHERE token_hash = $1) AS found",
    )
    .bind::<diesel::sql_types::Binary, _>(token_hash.as_slice())
    .get_result::<ResumeExists>(conn)
    .unwrap()
    .found
}

/// Gives the protocol runtime time to commit a detached link after its socket closes.
async fn wait_for_saved_resume_token(conn: &mut PgConnection, token_hash: &[u8; 32]) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !saved_resume_token(conn, token_hash) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the gateway persisted the interrupted Wire2 session");
}

/// Reopens the same application binding and proves the original resume token was redeemed.
async fn verify_bound_app_resume(
    bound: &mp_sdk_core::app_session::AppSession,
    interrupted: InterruptedAppSession,
    conn: &mut PgConnection,
) -> std::sync::Arc<mp_sdk_core::im::app_runtime::AppImSession> {
    wait_for_saved_resume_token(conn, &interrupted.token_hash).await;
    assert_eq!(
        diesel::sql_query(
            "UPDATE ab_im.wire2_resume_sessions
             SET session_expires_at_us = (EXTRACT(EPOCH FROM clock_timestamp()) * 1000000)::bigint + 70000000
             WHERE token_hash = $1",
        )
        .bind::<diesel::sql_types::Binary, _>(interrupted.token_hash.as_slice())
        .execute(conn)
        .unwrap(),
        1
    );

    let replacement = bound.im().await.unwrap();
    let client = replacement.runtime().unwrap().client();
    assert!(!std::sync::Arc::ptr_eq(
        &client.session_handle().unwrap().session,
        &interrupted.channel.session
    ));
    assert!(
        !saved_resume_token(conn, &interrupted.token_hash),
        "same-ticket IM replacement must redeem the detached resume token"
    );
    replacement
}

/// Confirms that the resumed authorization renews within the old credential's window.
async fn verify_bound_app_resume_renewal(replacement: &mp_sdk_core::im::app_runtime::AppImSession) {
    let mut renewed = replacement.subscribe_renewals();
    let expiry = *tokio::time::timeout(
        std::time::Duration::from_secs(5),
        renewed.wait_for(Option::is_some),
    )
    .await
    .expect("renewal uses the resumed session's near expiry, not the new bearer lifetime")
    .unwrap();
    assert!(
        expiry.unwrap() > (chrono::Utc::now() + chrono::Duration::minutes(10)).timestamp_micros()
    );
}

/// Watches the host-visible state and the same authenticated channel across renewal.
async fn observe_bound_im_readiness(
    bound: &mp_sdk_core::app_session::AppSession,
    im: &mp_sdk_core::im::app_runtime::AppImSession,
    events: &mut mp_sdk_core::readiness::ReadinessSubscription,
    opening_started: std::time::Instant,
    observation_secs: u64,
    credential_ttl_secs: i64,
) {
    use mp_sdk_core::readiness::{ConnectionState, ImState, ReadinessEvent};
    use std::{sync::Arc, time::Duration};

    let runtime = im.runtime().unwrap();
    let client = runtime.client();
    let channel = client.session_handle().unwrap();
    let tokens = bound.token_provider(&["im.session"]).unwrap();
    let original_access = tokens.current().await.unwrap();
    let mut renewals = im.subscribe_renewals();
    let mut confirmed = Vec::new();
    let mut observations = 0_u64;
    let mut cadence = tokio::time::interval(Duration::from_secs(5));
    cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let started = tokio::time::Instant::now();
    let deadline = started + Duration::from_secs(observation_secs);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            event = events.next() => {
                let ReadinessEvent::Readiness { vector } = event.expect("application readiness subscription closed");
                assert_eq!((vector.connection, vector.im), (ConnectionState::Online, ImState::CaughtUp));
            }
            _ = cadence.tick() => {
                let vector = bound.readiness().unwrap();
                assert_eq!((vector.connection, vector.im), (ConnectionState::Online, ImState::CaughtUp));
                assert_eq!(runtime.connection_state().await, mp_sdk_core::transport_manager::TransportState::Connected);
                assert!(Arc::ptr_eq(&channel.session, &client.session_handle().unwrap().session));
                assert!(!client.is_pong_timeout(), "Wire2 heartbeat was not answered");
                client.send_ping().await.unwrap();
                observations += 1;
                if observation_secs >= 60 && observations % 12 == 0 {
                    println!("BOUND_IM_READINESS elapsed_secs={} observations={observations} renewals={}", started.elapsed().as_secs(), confirmed.len());
                }
            }
            changed = renewals.changed() => {
                changed.expect("application IM renewal stopped");
                let expiry = (*renewals.borrow_and_update()).expect("gateway confirmed a new expiry");
                let earliest = Duration::from_secs((credential_ttl_secs - 121).max(0) as u64);
                assert!(opening_started.elapsed() >= earliest);
                assert!(expiry > chrono::Utc::now().timestamp_micros());
                let vector = events.current().unwrap();
                assert_eq!((vector.connection, vector.im), (ConnectionState::Online, ImState::CaughtUp));
                assert!(Arc::ptr_eq(&channel.session, &client.session_handle().unwrap().session));
                confirmed.push(expiry);
            }
        }
    }
    let vector = bound.readiness().unwrap();
    assert_eq!(
        (vector.connection, vector.im),
        (ConnectionState::Online, ImState::CaughtUp)
    );
    assert!(confirmed
        .last()
        .is_some_and(|&expiry| expiry > chrono::Utc::now().timestamp_micros()));
    if credential_ttl_secs == 900 {
        assert_eq!(
            confirmed.len(),
            1,
            "the release-length window crosses one scheduled renewal"
        );
        assert!(tokens.current().await.unwrap().access_token() != original_access.access_token());
    }
    assert!(Arc::ptr_eq(
        &channel.session,
        &client.session_handle().unwrap().session
    ));
    println!(
        "BOUND_IM_READINESS_PASS observed_secs={} observations={observations} renewals={}",
        started.elapsed().as_secs(),
        confirmed.len()
    );
}

/// Opens a disposable Scylla endpoint store while the fixture's Auth remains in PostgreSQL.
#[cfg(feature = "scylla-backend")]
async fn scylla_push_gateway(tenant: Uuid, app_id: i64) -> mp_server::repository::DatabaseManager {
    use mp_server::repository::{
        scylla_impl::{self, ScyllaTenantAppMappingRepository, ScyllaTenantRepository},
        DatabaseManager, NewTenantEntity, TenantAppMappingRepository, TenantRepository,
    };
    use scylla::client::session_builder::SessionBuilder;
    use std::sync::Arc;

    let points = std::env::var("SCYLLA_CONTACT_POINTS").expect("requires SCYLLA_CONTACT_POINTS");
    let keyspace = std::env::var("SCYLLA_KEYSPACE").expect("requires SCYLLA_KEYSPACE");
    let session = Arc::new(
        SessionBuilder::new()
            .known_nodes(&points.split(',').collect::<Vec<_>>())
            .use_keyspace(keyspace, true)
            .build()
            .await
            .expect("connect to the platform push test keyspace"),
    );
    scylla_impl::init_schema(&session).await.unwrap();
    ScyllaTenantRepository::new(Arc::clone(&session))
        .create(NewTenantEntity {
            id: tenant,
            name: "Platform IM push fixture".into(),
            domain: format!("platform-im-{tenant}.example"),
            config: None,
            status: Some("active".into()),
        })
        .await
        .unwrap();
    ScyllaTenantAppMappingRepository::new(Arc::clone(&session))
        .upsert(tenant, app_id, None)
        .await
        .unwrap();
    DatabaseManager::with_scylla_session(session)
}

/// Gets the endpoint owner from the authenticated Wire2 connection instead of the fixture inputs.
fn platform_push_owner(
    (tenant_id, app_id): (Uuid, i64),
    im: &mp_sdk_core::im::app_runtime::AppImSession,
) -> mp_server::repository::DeviceTokenEndpointOwnerScope {
    use mp_server::repository::{DeviceTokenEndpointOwnerScope, DeviceTokenOwnerRelation};

    let (user, device) = im
        .runtime()
        .unwrap()
        .client()
        .authenticated_account_device_refs()
        .unwrap();
    DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id,
        owner: DeviceTokenOwnerRelation {
            user_id: user.strip_prefix("acct_").unwrap().parse().unwrap(),
            device_id: device.strip_prefix("dev_").unwrap().parse().unwrap(),
        },
    }
}

/// Requires one active endpoint for the signed account and device.
async fn platform_push_endpoint(
    repository: &dyn mp_server::repository::DeviceTokenEndpointRepository,
    scope: &mp_server::repository::DeviceTokenEndpointOwnerScope,
) -> mp_server::repository::DeviceTokenEndpoint {
    let [endpoint] = repository
        .list_for_owner(scope)
        .await
        .unwrap()
        .try_into()
        .expect("expected one active platform endpoint");
    assert_eq!(endpoint.owner_snapshot, [scope.owner].into());
    endpoint
}

/// Verifies rotation and revocation against the same repository that serves the Wire2 RPCs.
async fn verify_platform_push_token_lifecycle(
    repository: &dyn mp_server::repository::DeviceTokenEndpointRepository,
    scope: (Uuid, i64),
    (sdk, im): (
        &mp_sdk_core::MpSdk,
        &mp_sdk_core::im::app_runtime::AppImSession,
    ),
    (peer_sdk, peer_im): (
        &mp_sdk_core::MpSdk,
        &mp_sdk_core::im::app_runtime::AppImSession,
    ),
) {
    use mp_sdk_core::PushTokenProvider;

    let left = platform_push_owner(scope, im);
    let right = platform_push_owner(scope, peer_im);
    assert_ne!(left.owner, right.owner);
    im.register_push_token(
        PushTokenProvider::Fcm,
        format!("original-{}", Uuid::new_v4()),
    )
    .await
    .unwrap();
    peer_im
        .register_push_token(PushTokenProvider::Fcm, format!("peer-{}", Uuid::new_v4()))
        .await
        .unwrap();
    let original = platform_push_endpoint(repository, &left).await;
    let peer = platform_push_endpoint(repository, &right).await;
    let next_token = format!("rotated-{}", Uuid::new_v4());
    im.register_push_token(PushTokenProvider::Fcm, next_token.clone())
        .await
        .unwrap();
    let rotated = platform_push_endpoint(repository, &left).await;
    assert_ne!(original.key, rotated.key);
    assert!(repository.find(&original.key).await.unwrap().is_none());
    im.register_push_token(PushTokenProvider::Fcm, next_token)
        .await
        .unwrap();
    let retry = platform_push_endpoint(repository, &left).await;
    assert_eq!((retry.key, retry.version), (rotated.key, rotated.version));

    im.runtime().unwrap().disconnect().await.unwrap();
    sdk.on_host_logout().await.unwrap();
    assert!(repository.list_for_owner(&left).await.unwrap().is_empty());
    assert_eq!(
        platform_push_endpoint(repository, &right).await.key,
        peer.key
    );
    assert_eq!(
        im.register_push_token(PushTokenProvider::Fcm, "after-logout".into())
            .await
            .unwrap_err()
            .error_code(),
        9010,
    );
    peer_sdk.on_host_logout().await.unwrap();
    assert!(repository.list_for_owner(&right).await.unwrap().is_empty());
}

/// Launches the other demo account in its own SDK instance and data directory.
async fn bind_im_peer(
    (config, signer, host_token): (
        mp_kernel::host_key::GeneratedHostKey,
        ed25519_dalek::SigningKey,
        mp_kernel::ids::OpaqueToken,
    ),
    origin: &str,
    app_ref: &str,
    miniapp_id: &str,
    storage_root: std::path::PathBuf,
) -> (
    std::sync::Arc<mp_sdk_core::MpSdk>,
    mp_sdk_core::app_session::AppSession,
) {
    let sdk = mp_sdk_core::MpSdkBuilder::new(mp_sdk_core::MpConfig {
        host_key: config.host_key,
        host_secret: config.secret,
        base_url: origin.into(),
        storage_root,
    })
    .device(
        "peer-device",
        "ios",
        std::sync::Arc::new(AppImSigner::new(signer)),
    )
    .im_wire2(app_ref, [0x7b; 32])
    .build()
    .await
    .unwrap();
    let plan = sdk.prepare_launch(miniapp_id).await.unwrap();
    let peer = sdk
        .bind_app(
            miniapp_id,
            mp_sdk_core::app_session::BindOptions {
                launch_ticket: plan.ticket.as_deref().unwrap(),
                host_user_token: Some(host_token.expose()),
            },
        )
        .await
        .unwrap();
    (sdk, peer)
}

/// Prepares and binds a native SDK with the host's existing device authority.
async fn bind_native_im_host(
    (config, signer, host_token): (
        mp_kernel::host_key::GeneratedHostKey,
        ed25519_dalek::SigningKey,
        mp_kernel::ids::OpaqueToken,
    ),
    origin: &str,
    app_ref: &str,
    miniapp_id: &str,
    storage_root: &std::path::Path,
    noise_key: [u8; 32],
) -> (
    std::sync::Arc<mp_sdk_ffi::MpSdk>,
    std::sync::Arc<mp_sdk_ffi::AppSession>,
) {
    let sdk = mp_sdk_ffi::MpSdkBuilder::new(
        mp_sdk_ffi::MpConfig {
            host_key: config.host_key,
            host_secret: config.secret.as_str().to_owned(),
            base_url: origin.into(),
            auth_issuer: None,
            storage_root: storage_root.to_str().unwrap().into(),
            device_id: "native-ffi-im-device".into(),
            platform: "ios".into(),
            device_public_key: signer.verifying_key().to_bytes().to_vec(),
            virtual_file_prefix: None,
            im: Some(mp_sdk_ffi::MpWire2Config {
                app_ref: app_ref.into(),
                noise_private_key: noise_key.to_vec(),
            }),
        },
        std::sync::Arc::new(AppImSigner::new(signer)),
    )
    .unwrap()
    .build()
    .await
    .unwrap();
    let plan = sdk.prepare_launch(miniapp_id.into()).await.unwrap();
    let bound = sdk
        .bind_app(
            miniapp_id.into(),
            mp_sdk_ffi::BindOptions {
                launch_ticket: plan.ticket.unwrap(),
                host_user_token: Some(host_token.expose().into()),
            },
        )
        .await
        .unwrap();
    (sdk, bound)
}

/// Checks two native hosts, durable replay and the lifetime of their bound handles.
async fn verify_bound_native_im(
    protocol: &mp_server::messaging::protocol_server::ProtocolServer,
    (left, first): &(
        std::sync::Arc<mp_sdk_ffi::MpSdk>,
        std::sync::Arc<mp_sdk_ffi::AppSession>,
    ),
    (right, second): &(
        std::sync::Arc<mp_sdk_ffi::MpSdk>,
        std::sync::Arc<mp_sdk_ffi::AppSession>,
    ),
    seed: &mut PgConnection,
    tenant: Uuid,
    wire_app_id: i64,
) {
    use mp_sdk_ffi::{ImHistoryQuery, ImPushTokenProvider, ImSendState, SdkError};
    use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;
    use std::{sync::Arc, time::Duration};

    let (first_tx, mut first_events) = tokio::sync::mpsc::unbounded_channel();
    let _first_watch = first
        .subscribe_im_messages(Arc::new(NativeImListener(first_tx)))
        .unwrap();
    let (peer_tx, mut peer_events) = tokio::sync::mpsc::unbounded_channel();
    let peer_watch = second
        .subscribe_im_messages(Arc::new(NativeImListener(peer_tx)))
        .unwrap();

    let attached = first.im().await.unwrap();
    let peer = second.im().await.unwrap();
    let users = diesel::sql_query(
        "SELECT im_user_id FROM mp_im.user_map WHERE tenant_id = $1 ORDER BY im_user_id",
    )
    .bind::<SqlUuid, _>(tenant)
    .load::<ProtocolUserId>(seed)
    .unwrap();
    let [lo, hi] = users.as_slice() else {
        panic!("expected two authenticated application accounts");
    };
    let conversation = format!("dm:{}:{}", lo.im_user_id, hi.im_user_id);
    let latest = |limit| ImHistoryQuery {
        before_conv_seq: None,
        after_conv_seq: None,
        around_conv_seq: None,
        limit,
    };
    assert!(matches!(
        attached.configure_outbox("/unused".into()).await,
        Err(SdkError::FeatureNotSupported { .. })
    ));

    // Releasing one foreign wrapper must leave the admitted app's link intact.
    drop(first.im().await.unwrap());
    attached
        .register_push_token(
            ImPushTokenProvider::Fcm,
            format!("native-fixture-{}", Uuid::now_v7()),
        )
        .await
        .unwrap();
    let push_owners = |seed: &mut PgConnection| {
        diesel::sql_query(
            "SELECT count(*) AS total FROM ab_im.device_token_endpoint_owners
             WHERE tenant_id = $1 AND app_id = $2",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(wire_app_id)
        .get_result::<AllocationCount>(seed)
        .unwrap()
        .total
    };
    assert_eq!(push_owners(seed), 1);

    let online = Uuid::now_v7().to_string();
    attached
        .send(conversation.clone(), online.clone(), "first online".into())
        .await
        .unwrap();
    let first_seq = wait_for_native_im_send(&attached, &online).await;
    let consumer = protocol
        .updates_manager()
        .build_event_consumer()
        .unwrap()
        .with_push_delivery(Arc::new(ConnectionManagerPushBridge::new(
            protocol.message_server().clone(),
        )));
    assert!(consumer.consume_once_async(32).await > 0);
    let live = native_incoming_message(&mut peer_events).await;
    assert_eq!(
        (live.conversation.as_str(), live.conv_seq),
        (conversation.as_str(), first_seq)
    );
    assert_eq!(live.text.as_deref(), Some("first online"));
    peer_watch.cancel();
    peer_watch.cancel();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), peer_events.recv())
            .await
            .unwrap()
            .is_none()
    );

    let original = attached
        .history(conversation.clone(), latest(10))
        .await
        .unwrap();
    assert_eq!(original.top_conv_seq, first_seq);
    let [sent] = original.messages.as_slice() else {
        panic!("expected one initial message");
    };
    assert!(sent.outgoing);
    assert_eq!(sent.text.as_deref(), Some("first online"));
    assert!(matches!(
        attached.history("dm:1:2".into(), latest(10)).await,
        Err(SdkError::InvalidInput { .. })
    ));
    assert!(matches!(
        attached
            .history(
                conversation.clone(),
                ImHistoryQuery {
                    before_conv_seq: Some(0),
                    ..latest(10)
                }
            )
            .await,
        Err(SdkError::InvalidInput { .. })
    ));

    attached.disconnect().await.unwrap();
    let offline = Uuid::now_v7().to_string();
    attached
        .send(conversation.clone(), offline.clone(), "first queued".into())
        .await
        .unwrap();
    assert_eq!(
        attached
            .send_status(offline.clone())
            .await
            .unwrap()
            .unwrap()
            .state,
        ImSendState::Queued
    );

    let mut last_reply = String::new();
    for index in 1..=5 {
        last_reply = Uuid::now_v7().to_string();
        peer.send(
            conversation.clone(),
            last_reply.clone(),
            format!("peer offline {index}"),
        )
        .await
        .unwrap();
        assert_eq!(
            wait_for_native_im_send(&peer, &last_reply).await,
            first_seq + index
        );
    }
    let replacement = first.im().await.unwrap();
    let replayed = wait_for_native_im_send(&replacement, &offline).await;
    assert_eq!(replayed, first_seq + 6);
    // The outbox receipt and the verified history head are committed separately.
    assert!(consumer.consume_once_async(32).await > 0);
    for index in 1..=5 {
        let incoming = native_incoming_message(&mut first_events).await;
        assert_eq!(
            (incoming.conversation.as_str(), incoming.conv_seq),
            (conversation.as_str(), first_seq + index)
        );
        assert_ne!(incoming.author_user_id, live.author_user_id);
        assert_eq!(incoming.text, Some(format!("peer offline {index}")));
    }
    let query = || ImHistoryQuery {
        before_conv_seq: Some(replayed),
        ..latest(5)
    };
    let history = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let page = replacement
                .history(conversation.clone(), query())
                .await
                .unwrap();
            if page.top_conv_seq >= replayed {
                break page;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the account did not commit the updated history head");
    assert_eq!(history.top_conv_seq, replayed);
    assert_eq!(history.messages.len(), 5);
    for (message, index) in history.messages.iter().zip((1..=5).rev()) {
        assert!(!message.outgoing);
        assert_eq!(message.conv_seq, first_seq + index);
        assert_eq!(
            message.text.as_deref(),
            Some(format!("peer offline {index}").as_str())
        );
        let json: serde_json::Value = serde_json::from_str(&message.message_json).unwrap();
        assert_eq!(json["key"]["convSeq"], message.conv_seq.to_string());
    }
    let session_ref =
        native_push_reference(seed, tenant, wire_app_id, lo.im_user_id, hi.im_user_id);
    assert_eq!(
        replacement
            .resolve_private_push_peer(session_ref.clone())
            .await
            .unwrap(),
        Some(peer.user_id().unwrap()),
        "the recipient can open the notified private chat after reconnecting"
    );
    assert_eq!(
        peer.resolve_private_push_peer(session_ref.clone())
            .await
            .unwrap(),
        Some(replacement.user_id().unwrap()),
        "each participant resolves the other account"
    );
    let unknown = mp_kernel::ids::PublicIdKind::ImConversation.encode(Uuid::now_v7().as_u128());
    assert_eq!(
        replacement
            .resolve_private_push_peer(unknown)
            .await
            .unwrap(),
        None
    );
    assert!(replacement
        .resolve_private_push_peer("mp_ses_wrong_kind".into())
        .await
        .is_err());
    replacement
        .send(conversation.clone(), offline.clone(), "first queued".into())
        .await
        .unwrap();
    assert_eq!(
        wait_for_native_im_send(&replacement, &offline).await,
        replayed
    );
    assert!(matches!(
        replacement
            .send(conversation.clone(), offline.clone(), "changed".into())
            .await,
        Err(SdkError::AlreadyExists { .. })
    ));
    replacement.disconnect().await.unwrap();
    let cached = replacement
        .history(conversation.clone(), query())
        .await
        .unwrap();
    assert_eq!(
        cached
            .messages
            .iter()
            .map(|msg| msg.conv_seq)
            .collect::<Vec<_>>(),
        history
            .messages
            .iter()
            .map(|msg| msg.conv_seq)
            .collect::<Vec<_>>(),
    );
    let active = first.im().await.unwrap();

    left.on_host_logout().await.unwrap();
    assert_eq!(push_owners(seed), 0);
    assert!(matches!(
        active.resolve_private_push_peer(session_ref).await,
        Err(SdkError::ApiError { .. })
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(after) = first_events.recv().await {
            assert!(after.outgoing, "duplicate incoming notification {after:?}");
        }
    })
    .await
    .expect("logout ended the native message subscription");
    assert!(matches!(
        active.send_status(offline).await,
        Err(SdkError::ApiError { .. })
    ));
    assert!(matches!(
        active.history(conversation.clone(), latest(10)).await,
        Err(SdkError::ApiError { .. })
    ));
    assert!(matches!(
        replacement.history(conversation, latest(10)).await,
        Err(SdkError::ApiError { .. })
    ));
    assert_eq!(
        wait_for_native_im_send(&peer, &last_reply).await,
        first_seq + 5
    );
    left.shutdown().await.unwrap();
    right.shutdown().await.unwrap();
}

/// Captures committed messages through the foreign callback interface.
struct NativeImListener(tokio::sync::mpsc::UnboundedSender<mp_sdk_ffi::ImMessageEvent>);

impl mp_sdk_ffi::ImMessageListener for NativeImListener {
    /// Forwards emitted values to the integration test.
    fn on_message(&self, event: mp_sdk_ffi::ImMessageEvent) {
        let _ = self.0.send(event);
    }

    /// The small integration fixture must fit in the queue.
    fn on_history_required(&self, skipped: u64) {
        panic!("native listener unexpectedly skipped {skipped} messages");
    }
}

/// Receives the next message sent by the other authenticated account.
async fn native_incoming_message(
    receiver: &mut tokio::sync::mpsc::UnboundedReceiver<mp_sdk_ffi::ImMessageEvent>,
) -> mp_sdk_ffi::ImMessageEvent {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let event = receiver.recv().await.expect("native listener closed");
            if !event.outgoing {
                break event;
            }
        }
    })
    .await
    .expect("native listener did not receive a private message")
}

/// Waits for Wire2 to commit a native submission and return its canonical sequence.
async fn wait_for_native_im_send(im: &mp_sdk_ffi::ImClient, id: &str) -> i64 {
    use mp_sdk_ffi::ImSendState;
    use std::time::Duration;

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = im.send_status(id.into()).await.unwrap() {
                match status.state {
                    ImSendState::Sent => return status.conv_seq.unwrap(),
                    ImSendState::Rejected => panic!("native IM send rejected: {status:?}"),
                    ImSendState::Queued => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("native IM send was not committed")
}

/// Opens the WSS session and waits for the initial difference before sending any messages.
async fn open_caught_up_app_im(
    session: &mp_sdk_core::app_session::AppSession,
) -> (
    std::sync::Arc<mp_sdk_core::im::app_runtime::AppImSession>,
    mp_sdk_core::readiness::ReadinessSubscription,
) {
    use mp_sdk_core::readiness::{ConnectionState, ImState};

    let mut events = session.subscribe_readiness().unwrap();
    let im = session.im().await.unwrap();
    if session.readiness().unwrap().im != ImState::CaughtUp {
        wait_for_readiness_event(&mut events, ConnectionState::Online, ImState::CaughtUp).await;
    }
    (im, events)
}

/// Exchanges PLAIN messages with real delivery, then recovers five offline updates from disk.
async fn verify_bound_app_messages(
    protocol: &mp_server::messaging::protocol_server::ProtocolServer,
    sender: &mp_sdk_core::app_session::AppSession,
    recipient: &mp_sdk_core::app_session::AppSession,
    recipient_sdk: &mp_sdk_core::MpSdk,
    interrupt: Option<(&InterruptedWssLink, &mut PgConnection)>,
) {
    use im_protocol::protocol::{
        message_content, message_envelope, ConversationKind, ConversationRef, MessageContent,
        MessageEnvelope, MessagesGetHistoryRequest, MessagesSendRequest, SealedPayload,
        TextContent,
    };
    use mp_sdk_core::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
    use mp_sdk_core::readiness::{ConnectionState as Connection, ImState as Im};
    use mp_sdk_core::updates::{
        native_storage::RusqliteUpdatesStorage, SdkUpdate, UpdateListener, UpdatesStorage,
    };
    use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;

    let (sender_im, _) = open_caught_up_app_im(sender).await;
    let (recipient_im, mut recipient_events) = open_caught_up_app_im(recipient).await;
    let scope = |im: &mp_sdk_core::im::app_runtime::AppImSession| {
        ProtocolClientRpcTransport::from_runtime(im.runtime().unwrap())
            .envelope_sync_scope()
            .unwrap()
    };
    let recipient_scope = scope(&recipient_im);
    let sender_scope = scope(&sender_im);
    let user_id = |account: &str| {
        account
            .strip_prefix("acct_")
            .unwrap()
            .parse::<i64>()
            .unwrap()
    };
    let recipient_id = user_id(&recipient_scope.account_ref);
    let sender_id = user_id(&sender_scope.account_ref);
    let conversation = ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: recipient_id.min(sender_id),
        user_hi: recipient_id.max(sender_id),
        ..Default::default()
    };
    let request = |random_id, text: &str| MessagesSendRequest {
        envelopes: vec![MessageEnvelope {
            version: 1,
            random_id,
            conversation: Some(conversation.clone()),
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
    };
    let mut sealed = request(99, "unavailable");
    sealed.envelopes[0].payload = Some(message_envelope::Payload::Sealed(SealedPayload::default()));
    assert_eq!(
        recipient_im.send(sealed).await.unwrap_err().error_code(),
        9012
    );

    let consumer = protocol
        .updates_manager()
        .build_event_consumer()
        .unwrap()
        .with_push_delivery(std::sync::Arc::new(ConnectionManagerPushBridge::new(
            protocol.message_server().clone(),
        )));
    let receipt = sender_im
        .send(request(100, "online-from-sender"))
        .await
        .unwrap();
    let sender_seq = receipt.results[0].key.as_ref().unwrap().conv_seq;
    let receipt = recipient_im
        .send(request(200, "online-from-recipient"))
        .await
        .unwrap();
    assert_eq!(
        receipt.results[0].key.as_ref().unwrap().conv_seq,
        sender_seq + 1
    );
    let (sender_events, mut sender_incoming) = tokio::sync::mpsc::unbounded_channel();
    let listener: std::sync::Arc<dyn UpdateListener> =
        std::sync::Arc::new(BoundImListener(sender_events));
    sender_im
        .register_update_listener(listener.clone())
        .unwrap();
    assert!(consumer.consume_once_async(32).await > 0);
    let received = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let SdkUpdate::NewMessage { message } = sender_incoming.recv().await.unwrap() {
                if message.from_id == recipient_id {
                    break message;
                }
            }
        }
    })
    .await
    .expect("online PUSH delivers the recipient's message event to the sender");
    assert_eq!(
        received.message_text.as_deref(),
        Some("online-from-recipient")
    );
    sender_im.unregister_update_listener(&listener).unwrap();

    let directory = recipient.namespace().file_dir(recipient_sdk.storage_root());
    let path = directory
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "sqlite3"))
        .unwrap();
    let store =
        RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), recipient_scope.app_id)
            .unwrap();
    let online = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let rows = store
                .read_envelope_history_records(
                    &recipient_scope,
                    sender_id,
                    sender_seq..=sender_seq + 1,
                    2,
                    true,
                )
                .await
                .unwrap();
            if rows.len() == 2 {
                break store
                    .get_envelope_sync_state(&recipient_scope)
                    .await
                    .unwrap()
                    .unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("online PUSH commits both messages in the local account store");

    let interrupted = interrupt.map(|(link, conn)| (link.cut(&recipient_im), conn));
    if interrupted.is_none() {
        recipient_im.runtime().unwrap().disconnect().await.unwrap();
    }
    wait_for_readiness_event(&mut recipient_events, Connection::Offline, Im::Recovering).await;
    if interrupted.is_some() {
        let cached = recipient_im
            .history(MessagesGetHistoryRequest {
                conversation: Some(conversation.clone()),
                before_conv_seq: sender_seq + 2,
                limit: 2,
                ..Default::default()
            })
            .await
            .expect("the interrupted application can still read verified local history");
        let positions: Vec<_> = cached
            .messages
            .iter()
            .map(|message| message.key.as_ref().unwrap().conv_seq)
            .collect();
        assert_eq!(positions, [sender_seq + 1, sender_seq]);
    }
    assert_eq!(sender.readiness().unwrap().im, Im::CaughtUp);
    for index in 1..=5 {
        let receipt = sender_im
            .send(request(1000 + index, &format!("offline-{index}")))
            .await
            .unwrap();
        assert!(!receipt.results[0].duplicate);
        assert_eq!(
            receipt.results[0].key.as_ref().unwrap().conv_seq,
            sender_seq + 1 + index
        );
    }
    assert!(consumer.consume_once_async(32).await > 0);
    assert_eq!(
        store
            .get_envelope_sync_state(&recipient_scope)
            .await
            .unwrap()
            .unwrap(),
        online
    );

    let resumed = interrupted.is_some();
    let recovered = if let Some((probe, conn)) = interrupted {
        verify_bound_app_resume(recipient, probe, conn).await
    } else {
        recipient.im().await.unwrap()
    };
    assert!(!std::sync::Arc::ptr_eq(&recovered, &recipient_im));
    assert_eq!(scope(&recovered), recipient_scope);
    wait_for_readiness_event(&mut recipient_events, Connection::Online, Im::CaughtUp).await;
    let positions = sender_seq + 2..=sender_seq + 6;
    let rows = store
        .read_envelope_history_records(&recipient_scope, sender_id, positions, 5, true)
        .await
        .unwrap();
    assert_eq!(
        rows.len(),
        5,
        "difference persisted the five offline messages before history"
    );
    let cursor = store
        .get_envelope_sync_state(&recipient_scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cursor.pts, online.pts + 5);
    assert!(cursor.seq >= online.seq);
    if resumed {
        verify_bound_app_resume_renewal(&recovered).await;
    }
    let history = recovered
        .history(MessagesGetHistoryRequest {
            conversation: Some(conversation),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    let offline: Vec<_> = history
        .messages
        .iter()
        .filter_map(|message| {
            let message_envelope::Payload::Plain(content) =
                message.envelope.as_ref()?.payload.as_ref()?
            else {
                return None;
            };
            let message_content::Kind::Text(text) = content.kind.as_ref()? else {
                return None;
            };
            text.text.strip_prefix("offline-")
        })
        .collect();
    assert_eq!(offline, ["5", "4", "3", "2", "1"]);
    if resumed {
        println!(
            "APP_IM_RESUME_DIFFERENCE_PASS online_messages=2 offline_messages={} pts_delta={}",
            rows.len(),
            cursor.pts - online.pts,
        );
    }
}

/// Persists three offline submissions and dispatches each exactly once after reconnecting.
async fn verify_bound_app_outbox(
    protocol: &mp_server::messaging::protocol_server::ProtocolServer,
    recipient: &mp_sdk_core::app_session::AppSession,
    sender: &mp_sdk_core::app_session::AppSession,
) {
    use im_protocol::protocol::{
        message_content, message_envelope, ConversationKind, ConversationRef, MessageContent,
        MessageEnvelope, MessagesGetHistoryRequest, TextContent,
    };
    use mp_sdk_core::im::app_runtime::AppOutboxStatus;
    use mp_sdk_core::updates::{SdkUpdate, UpdateListener};
    use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;

    let sender_im = sender.im().await.unwrap();
    let recipient_im = recipient.im().await.unwrap();
    let sender_ref = sender_im
        .runtime()
        .unwrap()
        .client()
        .authenticated_account_device_refs()
        .unwrap()
        .0;
    let recipient_ref = recipient_im
        .runtime()
        .unwrap()
        .client()
        .authenticated_account_device_refs()
        .unwrap()
        .0;
    let account_id = |account: &str| {
        account
            .strip_prefix("acct_")
            .unwrap()
            .parse::<i64>()
            .unwrap()
    };
    let from = account_id(&sender_ref);
    let to = account_id(&recipient_ref);
    let conversation = ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: from.min(to),
        user_hi: from.max(to),
        ..Default::default()
    };
    let (events, mut delivered) = tokio::sync::mpsc::unbounded_channel();
    let listener: std::sync::Arc<dyn UpdateListener> = std::sync::Arc::new(BoundImListener(events));
    recipient_im
        .register_update_listener(listener.clone())
        .unwrap();
    sender_im.runtime().unwrap().disconnect().await.unwrap();
    let mut entries = Vec::new();
    for index in 1..=3 {
        let client_id = Uuid::now_v7();
        let envelope = MessageEnvelope {
            version: 1,
            conversation: Some(conversation.clone()),
            payload: Some(message_envelope::Payload::Plain(MessageContent {
                kind: Some(message_content::Kind::Text(TextContent {
                    text: format!("queued-{index}"),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        };
        sender_im
            .queue_message(client_id, envelope.clone())
            .await
            .unwrap();
        assert_eq!(
            sender_im.outbox_status(client_id).await.unwrap(),
            Some(AppOutboxStatus::Queued)
        );
        entries.push((client_id, envelope));
    }

    let connected = sender.im().await.unwrap();
    let receipts = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let mut receipts = Vec::new();
            for (id, _) in &entries {
                if let Some(AppOutboxStatus::Sent(receipt)) =
                    connected.outbox_status(*id).await.unwrap()
                {
                    receipts.push(receipt);
                }
            }
            if receipts.len() == 3 {
                break receipts;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reconnect drains all three offline sends and persists their receipts");
    let mut invalid = entries[0].1.clone();
    invalid.version = 0;
    for ((id, envelope), receipt) in entries.into_iter().zip(receipts) {
        connected.queue_message(id, envelope.clone()).await.unwrap();
        assert_eq!(
            connected.outbox_status(id).await.unwrap(),
            Some(AppOutboxStatus::Sent(receipt))
        );
        let mut conflict = envelope;
        conflict.client_ts_ms = 123;
        assert_eq!(
            connected
                .queue_message(id, conflict)
                .await
                .unwrap_err()
                .error_code(),
            409
        );
    }
    let invalid_id = Uuid::now_v7();
    assert!(matches!(
        connected.queue_message(Uuid::nil(), invalid.clone()).await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        })
    ));
    assert_eq!(connected.outbox_status(invalid_id).await.unwrap(), None);
    connected.queue_message(invalid_id, invalid).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match connected.outbox_status(invalid_id).await.unwrap().unwrap() {
                AppOutboxStatus::Queued => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await
                }
                settled => {
                    assert_eq!(settled, AppOutboxStatus::Rejected { code: 400 });
                    break;
                }
            }
        }
    })
    .await
    .expect("outbox records the permanent server rejection");
    let consumer = protocol
        .updates_manager()
        .build_event_consumer()
        .unwrap()
        .with_push_delivery(std::sync::Arc::new(ConnectionManagerPushBridge::new(
            protocol.message_server().clone(),
        )));
    assert!(consumer.consume_once_async(32).await > 0);
    let observed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut texts = Vec::new();
        while texts.len() < 3 {
            if let SdkUpdate::NewMessage { message } = delivered.recv().await.unwrap() {
                if let Some(text) = message
                    .message_text
                    .filter(|text| text.starts_with("queued-"))
                {
                    texts.push(text);
                }
            }
        }
        texts
    })
    .await
    .expect("recipient commits the three messages as live SDK events");
    assert_eq!(observed, ["queued-1", "queued-2", "queued-3"]);
    recipient_im.unregister_update_listener(&listener).unwrap();
    let history = recipient_im
        .history(MessagesGetHistoryRequest {
            conversation: Some(conversation),
            limit: 20,
            ..Default::default()
        })
        .await
        .unwrap();
    let queued: Vec<_> = history
        .messages
        .iter()
        .filter_map(|message| {
            let message_envelope::Payload::Plain(content) =
                message.envelope.as_ref()?.payload.as_ref()?
            else {
                return None;
            };
            let message_content::Kind::Text(text) = content.kind.as_ref()? else {
                return None;
            };
            text.text.strip_prefix("queued-")
        })
        .collect();
    assert_eq!(queued, ["3", "2", "1"]);
}

/// Drives the native public ImClient API against platform Auth and the WSS gateway.
async fn verify_native_host_outbox(
    connect: impl Fn() -> tokio::task::JoinHandle<
        Result<mp_sdk_ffi::ImClient, mp_sdk_ffi::PlatformImOpenError>,
    >,
    sender: &mp_sdk_core::app_session::AppSession,
    recipient: &mp_sdk_core::app_session::AppSession,
    storage_root: String,
    db: &mut PgConnection,
) {
    use mp_sdk_ffi::{ImSendState, ImSendStatus};

    async fn user(bound: &mp_sdk_core::app_session::AppSession) -> i64 {
        bound
            .im()
            .await
            .unwrap()
            .runtime()
            .unwrap()
            .client()
            .authenticated_account_device_refs()
            .unwrap()
            .0
            .strip_prefix("acct_")
            .unwrap()
            .parse::<i64>()
            .unwrap()
    }
    let sender_id = user(sender).await;
    let recipient_id = user(recipient).await;
    let conversation = format!(
        "dm:{}:{}",
        sender_id.min(recipient_id),
        sender_id.max(recipient_id)
    );
    let client = connect().await.unwrap().unwrap();
    client.configure_outbox(storage_root.clone()).await.unwrap();
    client.disconnect().await.unwrap();
    let mut entries = Vec::new();
    for index in 1..=3 {
        let id = Uuid::now_v7().to_string();
        let text = format!("native-host-queued-{index}");
        client
            .send(conversation.clone(), id.clone(), text.clone())
            .await
            .unwrap();
        assert_eq!(
            client.send_status(id.clone()).await.unwrap().unwrap().state,
            ImSendState::Queued
        );
        entries.push((id, text));
    }
    drop(client);
    let connected = connect().await.unwrap().unwrap();
    connected.configure_outbox(storage_root).await.unwrap();
    let mut previous = 0;
    for (id, text) in entries {
        let status = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let status = connected.send_status(id.clone()).await.unwrap().unwrap();
                if status.state != ImSendState::Queued {
                    break status;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("an authenticated reopened native host replays its queue");
        let ImSendStatus {
            state: ImSendState::Sent,
            conv_seq: Some(sequence),
            random_id: Some(random),
            ..
        } = status
        else {
            panic!("expected the Wire2 send receipt, got {status:?}");
        };
        assert!(sequence > previous);
        previous = sequence;
        connected
            .send(conversation.clone(), id.clone(), text.clone())
            .await
            .unwrap();
        assert_eq!(
            connected.send_status(id.clone()).await.unwrap(),
            Some(status)
        );
        assert!(matches!(
            connected
                .send(conversation.clone(), id, text + "-conflict")
                .await,
            Err(mp_sdk_ffi::SdkError::AlreadyExists { .. })
        ));
        let stored = diesel::sql_query(format!(
            "SELECT count(*) AS total FROM ab_im.im_messages
             WHERE conversation_id = '{conversation}' AND sender_user_id = {sender_id}
               AND conv_seq = {sequence} AND random_id = {random}"
        ))
        .get_result::<AllocationCount>(db)
        .unwrap();
        assert_eq!(stored.total, 1);
    }

    connected
        .register_push_token(
            mp_sdk_ffi::ImPushTokenProvider::Fcm,
            format!("native-{}", Uuid::new_v4()),
        )
        .await
        .expect("a native client carrying platform authorization registers a push token");
    let registered = |db: &mut PgConnection| {
        diesel::sql_query(format!(
            "SELECT count(*) AS total FROM ab_im.device_token_endpoint_owners
             WHERE user_id = {sender_id}"
        ))
        .get_result::<AllocationCount>(db)
        .unwrap()
        .total
    };
    assert_eq!(registered(db), 1);
    connected
        .on_host_logout()
        .await
        .expect("platform host logout removes the endpoint and closes the connected client");
    assert!(matches!(
        connected
            .register_push_token(
                mp_sdk_ffi::ImPushTokenProvider::Fcm,
                "after-logout".to_owned()
            )
            .await,
        Err(mp_sdk_ffi::SdkError::NotInitialized { .. })
    ));
    assert_eq!(registered(db), 0);
}

/// Exercises the C ABI from a real Dart isolate with the proof key held by the fixture.
async fn verify_dart_platform_push(
    dart: std::ffi::OsString,
    config: serde_json::Value,
    signer: &ed25519_dalek::SigningKey,
    owners: impl Fn(&mut PgConnection) -> i64,
    db: &mut PgConnection,
) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ed25519_dalek::Signer;
    use std::{path::Path, process::Stdio};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::Command;

    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/bindings-dart");
    let mut child = Command::new(dart)
        .current_dir(package)
        .args([
            "--packages=.dart_tool/package_config.json",
            "tool/im_platform_push_smoke.dart",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut proofs = 0;
    for (request, expected) in [
        (config, "ready"),
        (
            serde_json::json!({"action":"register","token":format!("dart-platform-{}", Uuid::new_v4())}),
            "registered",
        ),
        (serde_json::json!({"action":"renewal"}), "renewed"),
        (serde_json::json!({"action":"logout"}), "logged-out"),
    ] {
        input
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                let line = output
                    .next_line()
                    .await
                    .unwrap()
                    .expect("Dart exited before acknowledging the platform operation");
                if let Some(body) = line.strip_prefix("IM_HOST_PROOF ") {
                    let proof: serde_json::Value = serde_json::from_str(body).unwrap();
                    let bytes = STANDARD.decode(proof["payload"].as_str().unwrap()).unwrap();
                    let reply = serde_json::json!({
                        "action":"proof", "id":proof["id"],
                        "signature":STANDARD.encode(signer.sign(&bytes).to_bytes()),
                    });
                    input
                        .write_all(format!("{reply}\n").as_bytes())
                        .await
                        .unwrap();
                    proofs += 1;
                } else if let Some(result) = line.strip_prefix("IM_HOST_RESULT ") {
                    assert_eq!(result, expected);
                    break;
                }
            }
        })
        .await
        .expect("Dart host response timed out");
        assert_eq!(
            owners(db),
            i64::from(matches!(expected, "registered" | "renewed"))
        );
    }
    assert!(
        proofs >= 2,
        "Dart must sign both initial and renewal proofs"
    );
    drop(input);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .expect("Dart must close its signer and completion callbacks")
            .unwrap()
            .success()
    );
}

/// Captures updates delivered by the production SDK event callback.
struct BoundImListener(tokio::sync::mpsc::UnboundedSender<mp_sdk_core::updates::SdkUpdate>);

impl mp_sdk_core::updates::UpdateListener for BoundImListener {
    /// Hands a committed SDK update to the async test without blocking the reader.
    fn on_update(&self, update: mp_sdk_core::updates::SdkUpdate) {
        let _ = self.0.send(update);
    }
}

/// Provisions the real demo host and returns the selected account's durable identifiers.
fn seed_im_demo(
    url: &str,
    key_dir: &std::path::Path,
    host_user_id: &str,
) -> (Uuid, Uuid, i64, Uuid) {
    use mp_kernel::ids::PublicIdKind;

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mp-server"))
        .current_dir(key_dir)
        .env_clear()
        .env("RUN_MODE", "development")
        .env("DATABASE_URL", url)
        .env("KMS_BACKEND", "local")
        .env("KMS_LOCAL_KEY_FILE", key_dir.join("wrapper"))
        .env("KMS_TENANT_KEY_WRAP_REF", FIXTURE_TENANT_WRAP_REF)
        .env("KMS_HOST_KEY_WRAP_REF", "host-test-wrap")
        .args(["seed", "sample-app", "--with-im"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "could not seed the IM demo host: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("invalid IM demo receipt");
    let im = &receipt["im"];
    let user = im["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|user| user["host_user_id"] == host_user_id)
        .expect("demo host account missing");
    let decode = |kind: PublicIdKind, value: &serde_json::Value| {
        Uuid::from_u128(kind.decode(value.as_str().unwrap()).unwrap())
    };
    (
        decode(PublicIdKind::Tenant, &receipt["tenant_ref"]),
        decode(PublicIdKind::Host, &receipt["host_ref"]),
        im["app_id"].as_i64().unwrap(),
        decode(PublicIdKind::EndUser, &user["user_ref"]),
    )
}

/// Registers a test mini-app and its current user consent and host authorization.
fn seed_im_oauth_client(
    conn: &mut PgConnection,
    tenant: Uuid,
    host: Uuid,
    user: Uuid,
    miniapp: Uuid,
) {
    let org = Uuid::now_v7();
    conn.batch_execute(&format!(
        "INSERT INTO public.users (id, tenant_id, username, email, password_hash)
           VALUES (842, '{tenant}', 'im-oauth-dev', 'im-oauth@example.test', 'fixture');
         INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
           VALUES ('{org}', '{tenant}', 'im-oauth-org', 'OAuth demo org', 842, 'active');
         INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name, state, approved_scopes)
           VALUES ('{miniapp}', '{tenant}', '{org}', 'mp_app_imtest', 'IM OAuth demo', 'active', ARRAY['im.session']);
         INSERT INTO mp_release.miniapp_host_binding (tenant_id, miniapp_id, host_app_id, state)
           VALUES ('{tenant}', '{miniapp}', '{host}', 'approved');
         INSERT INTO mp_auth.consent (tenant_id, user_id, miniapp_id, scopes)
           VALUES ('{tenant}', '{user}', '{miniapp}', ARRAY['im.session']);"
    )).unwrap();
}

/// Issues an isolated access-token fixture without requiring the upstream OAuth code flow.
fn seed_im_oauth_access(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
    im_scope: bool,
    expires_at: chrono::DateTime<chrono::Utc>,
) -> mp_kernel::ids::OpaqueToken {
    use mp_kernel::ids::{OpaqueToken, TokenPrefix};

    let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let digest = hex::encode(access.hash());
    let scope = if im_scope { "im.session" } else { "openid" };
    conn.batch_execute(&format!(
        "INSERT INTO mp_auth.access_token (token_hash, tenant_id, kind, user_id, client_id, scopes, expires_at)
         VALUES (decode('{digest}', 'hex'), '{tenant}', 'user', '{user}', 'mp_app_imtest.sdk', ARRAY['{scope}'], '{expires_at}');"
    )).unwrap();
    access
}

/// Waits for the WebSocket adapter to persist its detached envelope session.
async fn wait_for_platform_resume(conn: &mut PgConnection, session: Uuid) {
    #[derive(QueryableByName)]
    struct PendingResume {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        saved: bool,
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let row = diesel::sql_query(
                "SELECT EXISTS (SELECT 1 FROM ab_im.wire2_resume_sessions WHERE auth_session_id = $1) AS saved",
            ).bind::<SqlUuid, _>(session).get_result::<PendingResume>(conn).unwrap();
            if row.saved {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }).await.expect("persist the authorization scope for Wire2 resume");
}

/// Confirms a denied OAuth exchange leaves the IM identity registry untouched.
#[rstest::rstest]
#[case::tenant_suspended(
    "UPDATE public.tenants SET state = 'suspended' WHERE domain = 'im-denials.example';",
    403,
    1301,
    None
)]
#[case::account_not_bound(
    "UPDATE mp_auth.device_session SET user_id = NULL;",
    403,
    3801,
    Some("account_not_bound")
)]
#[case::device_revoked("UPDATE mp_auth.device_key SET state = 'revoked';", 401, 3414, None)]
#[case::host_not_enabled(
    "DELETE FROM ab_im.tenant_app_id_mappings WHERE app_id = 714;",
    404,
    3800,
    Some("host_not_enabled")
)]
#[case::tenant_disabled(
    "INSERT INTO mp_saas.tenant_settings (tenant_id, auth_policy)
      SELECT id, '{\"disabled_scopes\":[\"im.session\"]}'::jsonb
      FROM public.tenants WHERE domain = 'im-denials.example';",
    403,
    3801,
    Some("tenant_disabled")
)]
#[actix_web::test]
async fn should_deny_im_credentials_without_allocating_identity_when_authority_rejected(
    #[case] reject_authority: &str,
    #[case] expected_status: u16,
    #[case] expected_code: i64,
    #[case] expected_reason: Option<&str>,
) {
    use std::{collections::BTreeSet, sync::Arc};

    use actix_web::{http::header, test, web, App};
    use chrono::Utc;
    use diesel::r2d2::{ConnectionManager, Pool};
    use ed25519_dalek::{Signer, SigningKey};
    use mp_kernel::ids::{OpaqueToken, TokenPrefix};
    use mp_server::{
        config::AppConfig,
        roles::Surface,
        security::kms::LocalKmsEnvelope,
        services::{
            device_certificate::DeviceCertificateService,
            im_credentials::{ImCredentialService, ImCredentialSettings},
            tenant_key::TenantKeyService,
        },
        surfaces::{self, device_session::DeviceSessionVerifier, SurfaceChains},
        worker::SystemClock,
    };

    // given
    let url = pg_test_db::fresh_database_url("im_credential_denials");
    let mut seed = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let user = Uuid::now_v7();
    let token = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let digest = token.hash();
    let digest_hex = hex::encode(digest);
    let device_signer = SigningKey::from_bytes(&[0x42; 32]);
    let public_key = hex::encode(device_signer.verifying_key().to_bytes());
    let now = Utc::now();
    seed.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'IM OAuth', 'im-denials.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms, user_source)
         VALUES ('{host}', '{tenant}', 'hosts_im_denials', 'IM denial host', ARRAY['web'], 'native');
         INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source)
         VALUES ('{user}', '{tenant}', 'im-denial-user', 'native');
         INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, user_id, device_hash, public_key)
         VALUES ('{device}', '{tenant}', '{host}', '{user}', decode(repeat('01', 32), 'hex'), decode('{public_key}', 'hex'));
         INSERT INTO mp_auth.device_session (token_hash, tenant_id, device_key_id, user_id, created_at, expires_at)
         VALUES (decode('{digest_hex}', 'hex'), '{tenant}', '{device}', '{user}', '{now}', '{now}'::timestamptz + interval '1 hour');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 714, '{host}', 'production');
         {reject_authority}"
    )).unwrap();

    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(format!(
            "{url}&options=-c%20role%3Dmp_auth_app"
        )))
        .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_file = keys.path().join("key");
    std::fs::write(&key_file, [0x17; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_file).unwrap());
    let config = AppConfig::load_from(
        keys.path(),
        &[
            ("KMS_BACKEND".into(), "local".into()),
            (
                "DEVICE_CERT_SIGNING_KEY_REF".into(),
                format!("local:{}", key_file.display()),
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
    let settings = ImCredentialSettings::new(
        "wss://im.example.test/ws".into(),
        [0x53; 32],
        "production",
        900,
    )
    .unwrap();
    let clock = Arc::new(SystemClock);
    let service = ImCredentialService::new(
        pool.clone(),
        TenantKeyService::new(pool.clone(), kms, "im-test-wrap"),
        DeviceCertificateService::new(pool.clone(), signer, clock.clone()),
        &[0x31; 32],
        settings,
        clock.clone(),
    );
    let mut chains = SurfaceChains::offline();
    chains.features.im = true;
    let served = BTreeSet::from([Surface::OAuth]);
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(DeviceSessionVerifier::new(pool, clock)))
            .app_data(web::Data::new(service))
            .configure(|cfg| surfaces::configure(cfg, &served, &chains, surfaces::mount_all)),
    )
    .await;
    let noise_key = im_protocol::wire2::keys::x25519_public(&[0x7a; 32]);
    let input = mp_kernel::im_device_proof::signing_input(&digest, &noise_key);
    let request = test::TestRequest::post()
        .uri("/oauth2/im:credentials")
        .insert_header((header::AUTHORIZATION, format!("Device {}", token.expose())))
        .insert_header(("X-Wire2-Device-Key", hex::encode(noise_key)))
        .insert_header((
            "X-Wire2-Device-Proof",
            hex::encode(device_signer.sign(&input).to_bytes()),
        ))
        .set_json(serde_json::json!({}))
        .to_request();

    // when
    let response = test::call_service(&app, request).await;

    // then
    let status = response.status().as_u16();
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(
        (status, body["code"].as_i64()),
        (expected_status, Some(expected_code))
    );
    assert_eq!(body["details"]["reason"].as_str(), expected_reason);

    let rows = diesel::sql_query(
        "SELECT (SELECT count(*) FROM mp_im.user_map)
              + (SELECT count(*) FROM ab_im.device_ids WHERE device_key_id IS NOT NULL)
              + (SELECT count(*) FROM mp_auth.device_session WHERE im_session_id IS NOT NULL) AS total",
    )
    .get_result::<AllocationCount>(&mut seed)
    .unwrap();
    assert_eq!(rows.total, 0);
}

/// Confirms stable key bindings and preserves a prior legacy reservation at a colliding ID.
#[test]
fn should_derive_same_device_id_when_same_device_key() {
    let url = pg_test_db::fresh_database_url("platform_im_device_id");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let key = Uuid::from_u128(1);
    let conflicting_key = Uuid::from_u128(2);
    let previously_registered_key = Uuid::from_u128(4);
    let concurrent_key = Uuid::from_u128(5);
    let tenant_key = [0x31; 32];
    // Reference vectors for HMAC-SHA256(tenant_key, "imdev\0" || UUID network bytes).
    let expected = 2_331_334_919_312_116_945_i64;
    let legacy_id = 5_313_939_497_136_047_234_i64;
    let previously_registered_id = 4_555_844_490_131_984_577_i64;
    let concurrent_device_id = 8_905_300_139_260_306_481_i64;
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'Devices', 'device-id.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
         VALUES ('{host}', '{tenant}', 'hosts_devices', 'Device host', ARRAY['web']);
         INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key)
         VALUES ('{key}', '{tenant}', '{host}', decode(repeat('01', 32), 'hex'), decode(repeat('91', 32), 'hex')),
                ('{conflicting_key}', '{tenant}', '{host}', decode(repeat('02', 32), 'hex'), decode(repeat('92', 32), 'hex')),
                ('{previously_registered_key}', '{tenant}', '{host}', decode(repeat('04', 32), 'hex'), decode(repeat('94', 32), 'hex')),
                ('{concurrent_key}', '{tenant}', '{host}', decode(repeat('05', 32), 'hex'), decode(repeat('95', 32), 'hex'));
         INSERT INTO ab_im.device_ids (device_id, created_at, updated_at) VALUES ({legacy_id}, 1, 1);
         INSERT INTO ab_im.device_ids (device_id, created_at, updated_at, device_key_id)
         VALUES ({previously_registered_id}, 1, 1, '{previously_registered_key}');
         SET ROLE ab_im_app;"
    ))
    .unwrap();

    assert_eq!(
        register_platform_device_id(&mut conn, key, &tenant_key).unwrap(),
        expected
    );
    assert_eq!(
        register_platform_device_id(&mut conn, key, &tenant_key).unwrap(),
        expected
    );
    assert_eq!(
        register_platform_device_id(&mut conn, previously_registered_key, &tenant_key).unwrap(),
        previously_registered_id
    );
    assert_eq!(owner(&mut conn, expected), Some(key));
    assert!(matches!(
        register_platform_device_id(&mut conn, conflicting_key, &tenant_key),
        Err(RepositoryError::AlreadyExists(_))
    ));
    assert_eq!(owner(&mut conn, legacy_id), None);
    assert!(matches!(
        register_platform_device_id(&mut conn, Uuid::nil(), &tenant_key),
        Err(RepositoryError::Validation(_))
    ));
    assert!(register_platform_device_id(&mut conn, Uuid::from_u128(3), &tenant_key).is_err());

    let barrier = Barrier::new(4);
    std::thread::scope(|scope| {
        let requests = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut conn = PgConnection::establish(&url).unwrap();
                    conn.batch_execute("SET ROLE ab_im_app").unwrap();
                    barrier.wait();
                    register_platform_device_id(&mut conn, concurrent_key, &tenant_key).unwrap()
                })
            })
            .collect::<Vec<_>>();
        for request in requests {
            assert_eq!(request.join().unwrap(), concurrent_device_id);
        }
    });
    assert_eq!(owner(&mut conn, concurrent_device_id), Some(concurrent_key));

    conn.batch_execute(&format!(
        "RESET ROLE; DELETE FROM mp_auth.device_key WHERE id = '{key}'; SET ROLE ab_im_app;",
    ))
    .unwrap();
    assert_eq!(owner(&mut conn, expected), None);
}

/// Supplies the same registered host key to launch binding and IM credential proof.
struct AppImSigner {
    key: ed25519_dalek::SigningKey,
    signatures: std::sync::atomic::AtomicUsize,
}

impl AppImSigner {
    /// Starts a signer with an empty count so the fixture can verify challenge execution.
    fn new(key: ed25519_dalek::SigningKey) -> Self {
        Self {
            key,
            signatures: Default::default(),
        }
    }

    /// Reports the number of proofs completed through the SDK signing port.
    fn signatures(&self) -> usize {
        self.signatures.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl mp_sdk_ffi::PlatformDeviceSigner for AppImSigner {
    /// Signs the FFI launch and Wire2 challenges with the fixture's enrolled key.
    fn sign_device(&self, input: Vec<u8>) -> Result<Vec<u8>, mp_sdk_ffi::SdkError> {
        use ed25519_dalek::Signer;
        Ok(self.key.sign(&input).to_bytes().to_vec())
    }
}

#[async_trait::async_trait]
impl mp_sdk_core::device_session::DeviceSigner for AppImSigner {
    fn public_key(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }

    async fn sign(&self, input: &[u8]) -> mp_sdk_core::SdkResult<[u8; 64]> {
        use ed25519_dalek::Signer;
        let mut signature = self.key.sign(input).to_bytes();
        if input == b"tampered-peer" {
            signature[0] ^= 1;
        }
        self.signatures
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(signature)
    }
}

/// Sends an encrypted 1 KiB payload between two independently bound native SDK processes.
async fn verify_bound_p2p_link(
    probe: &std::ffi::OsStr,
    mut first: serde_json::Value,
    mut second: serde_json::Value,
    seed: &mut PgConnection,
    app_id: i64,
) {
    use serde_json::json;

    let args = [
        "--exact",
        "should_start_and_reuse_an_application_p2p_listener",
        "--nocapture",
        "--ignored",
    ];
    let android_receiver_screen = std::env::var_os("MP_TEST_F7_P2P_RECEIVER_SCREEN").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let android_dual_screen = std::env::var_os("MP_TEST_F7_P2P_DUAL_SCREEN").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let ios_dual_screen = std::env::var_os("MP_TEST_F7_IOS_P2P_DUAL_SCREEN").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let harmony_panel = std::env::var_os("MP_TEST_F7_HARMONY_P2P_PANEL").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let cross_simulators = std::env::var_os("MP_TEST_F7_P2P_CROSS_SIMULATORS").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    assert!(!(ios_dual_screen && android_receiver_screen));
    assert!(!(harmony_panel && (ios_dual_screen || android_receiver_screen)));
    if cross_simulators {
        assert!(android_receiver_screen && !android_dual_screen);
        first["cross_simulator_target"] = json!("ios");
        second["cross_simulator_target"] = json!("android");
    }
    let dual_presentation = android_dual_screen || ios_dual_screen || harmony_panel;
    let receiver_presentation = android_receiver_screen || ios_dual_screen || harmony_panel;
    if android_dual_screen {
        assert!(
            android_receiver_screen,
            "dual P2P screens require the receiver screen"
        );
        first["android_p2p_sender"] = json!(true);
        first["p2p_receiver_screen"] = json!(true);
    }
    if android_receiver_screen {
        second["p2p_receiver_screen"] = json!(true);
    }
    if ios_dual_screen {
        first["ios_p2p_role"] = json!("sender");
        second["ios_p2p_role"] = json!("receiver");
    }
    let mut left = NativeHostProbe::start(probe, &args, first).await;
    // The two applications on a single device need separate foreground launches.
    let left_screen_listener = if android_dual_screen || ios_dual_screen {
        Some(left.read("BOUND_P2P_LISTENER ").await)
    } else {
        None
    };
    let mut right = NativeHostProbe::start(probe, &args, second.clone()).await;
    let (left_peer, right_peer) = match left_screen_listener {
        Some(left_peer) => (left_peer, right.read("BOUND_P2P_LISTENER ").await),
        None => tokio::join!(
            left.read("BOUND_P2P_LISTENER "),
            right.read("BOUND_P2P_LISTENER ")
        ),
    };
    let left_peer = read_bound_p2p_peer(seed, &left_peer, app_id, dual_presentation);
    let right_peer = read_bound_p2p_peer(seed, &right_peer, app_id, receiver_presentation);
    assert_eq!(left_peer.app_id, app_id);
    assert_eq!(right_peer.app_id, app_id);
    assert_ne!(left_peer.account_id, right_peer.account_id);
    assert_ne!(left_peer.endpoint_id, right_peer.endpoint_id);
    left.write(json!({"action": "peer_event", "peer": right_peer, "found": true}))
        .await;
    assert_eq!(left.read("BOUND_P2P_PEER_EVENT ").await, "true");
    let sent =
        verify_direct_p2p_payload(&mut left, &left_peer, &mut right, &right_peer, 0x6e).await;
    if dual_presentation || cross_simulators {
        right
            .write(json!({"action": "peer_event", "peer": left_peer, "found": true}))
            .await;
        assert_eq!(right.read("BOUND_P2P_PEER_EVENT ").await, "true");
        let returned =
            verify_direct_p2p_payload(&mut right, &right_peer, &mut left, &left_peer, 0x6f).await;
        assert_ne!(sent, returned);
    }
    right.finish().await;
    // The fixture advances the online directory lifetime without waiting 120 seconds.
    let expired = diesel::sql_query(
        "UPDATE ab_im.p2p_peers SET expires_at = 0 WHERE app_id = $1 AND endpoint_id = $2",
    )
    .bind::<BigInt, _>(right_peer.app_id)
    .bind::<Text, _>(&right_peer.endpoint_id)
    .execute(seed)
    .unwrap();
    assert_eq!(expired, 1);
    left.write(json!({"action": "peer_event", "peer": right_peer, "found": false}))
        .await;
    assert_eq!(left.read("BOUND_P2P_PEER_EVENT ").await, "false");
    left.write(json!({"action": "send_offline"})).await;
    let queued = left.read("BOUND_P2P_QUEUED ").await;
    assert_ne!(Uuid::parse_str(&queued).unwrap(), sent);
    #[derive(QueryableByName)]
    struct MailboxReceipt {
        #[diesel(sql_type = diesel::sql_types::Binary)]
        encrypted_payload: Vec<u8>,
        #[diesel(sql_type = Text)]
        trace_id: String,
    }
    let mailbox = diesel::sql_query(
        "SELECT encrypted_payload, trace_id::text FROM ab_im.p2p_mailbox_items
         WHERE app_id = $1 AND sender_account_id = $2 AND sender_device_id = $3
           AND target_account_id = $4 AND target_device_id = $5 AND route = 3",
    )
    .bind::<BigInt, _>(left_peer.app_id)
    .bind::<BigInt, _>(left_peer.account_id)
    .bind::<BigInt, _>(left_peer.device_id)
    .bind::<BigInt, _>(right_peer.account_id)
    .bind::<BigInt, _>(right_peer.device_id)
    .get_result::<MailboxReceipt>(seed)
    .expect("offline send accepted by the device mailbox");
    assert_eq!(mailbox.encrypted_payload, vec![0x71; 1024]);
    assert_eq!(mailbox.trace_id, queued);
    left.write(json!({"action": "check_mailbox_empty"})).await;
    left.read("BOUND_P2P_MAILBOX_EMPTY").await;
    left.finish().await;
    let mut restarted = NativeHostProbe::start(probe, &args, second).await;
    let restarted_listener = restarted.read("BOUND_P2P_LISTENER ").await;
    let restarted_peer =
        read_bound_p2p_peer(seed, &restarted_listener, app_id, receiver_presentation);
    assert_eq!(restarted_peer.device_id, right_peer.device_id);
    assert_ne!(restarted_peer.endpoint_id, right_peer.endpoint_id);
    restarted
        .write(json!({"action": "sync_mailbox", "trace_id": queued}))
        .await;
    assert_eq!(restarted.read("BOUND_P2P_MAILBOX_SYNC ").await, queued);
    restarted.finish().await;
    if receiver_presentation {
        #[derive(QueryableByName)]
        struct RemainingMailboxItems {
            #[diesel(sql_type = BigInt)]
            count: i64,
        }
        let remaining = diesel::sql_query(
            "SELECT count(*) AS count FROM ab_im.p2p_mailbox_items
             WHERE app_id = $1 AND trace_id::text = $2",
        )
        .bind::<BigInt, _>(right_peer.app_id)
        .bind::<Text, _>(&queued)
        .get_result::<RemainingMailboxItems>(seed)
        .expect("check mailbox storage after screen acknowledgement");
        assert_eq!(remaining.count, 0);
    }
    if android_receiver_screen {
        println!("BOUND_ANDROID_P2P_RECEIVER_UI_PASS direct_bytes=1024 mailbox_bytes=1024 replayed=1 acknowledged=1");
    }
    if cross_simulators {
        println!(
            "BOUND_ANDROID_IOS_P2P_PASS direct_messages=2 bytes_each=1024 queued=1 acknowledged=1"
        );
    } else if harmony_panel {
        println!("BOUND_HARMONY_P2P_PANEL_PASS direct_messages=2 bytes_each=1024 peers_discovered=2 peers_disappeared=1 queued=1 acknowledged=1");
    } else if ios_dual_screen {
        println!("BOUND_IOS_P2P_DUAL_UI_PASS direct_messages=2 bytes_each=1024 peers_discovered=2 peers_disappeared=1 queued=1 acknowledged=1");
    } else if android_dual_screen {
        println!("BOUND_ANDROID_P2P_DUAL_UI_PASS direct_messages=2 bytes_each=1024 peers_discovered=2 peers_disappeared=1 queued=1 acknowledged=1");
    } else {
        println!(
            "BOUND_P2P_LISTENER_PASS endpoints=2 peer_processes=2 bytes=1024 peer_events=2 queued=1 received=1 replayed=1"
        );
    }
}

/// Checks that both sides report the same trace for a direct send of the given sample.
async fn verify_direct_p2p_payload(
    sender: &mut NativeHostProbe,
    sender_id: &mp_sdk_core::p2p::P2pPeerId,
    receiver: &mut NativeHostProbe,
    receiver_id: &mp_sdk_core::p2p::P2pPeerId,
    payload_byte: u8,
) -> Uuid {
    use serde_json::json;

    sender
        .write(json!({"action": "send", "peer": receiver_id, "payload_byte": payload_byte}))
        .await;
    let sent = sender.read("BOUND_P2P_SENT ").await;
    receiver
        .write(json!({"action": "receive", "peer": sender_id, "payload_byte": payload_byte, "trace_id": sent}))
        .await;
    let received = receiver.read("BOUND_P2P_RECEIVED ").await;
    let trace = Uuid::parse_str(&sent).unwrap();
    assert_eq!(trace, Uuid::parse_str(&received).unwrap());
    trace
}

/// Reads typed SDK identity or resolves a rendered endpoint through the app-scoped directory.
fn read_bound_p2p_peer(
    database: &mut PgConnection,
    report: &str,
    app_id: i64,
    screen: bool,
) -> mp_sdk_core::p2p::P2pPeerId {
    if !screen {
        return serde_json::from_str(report).unwrap();
    }
    #[derive(QueryableByName)]
    struct Coordinates {
        #[diesel(sql_type = BigInt)]
        account_id: i64,
        #[diesel(sql_type = BigInt)]
        device_id: i64,
    }
    let endpoint_id: String =
        serde_json::from_str(report).expect("endpoint displayed by the native screen");
    let device = diesel::sql_query(
        "SELECT account_id, device_id FROM ab_im.p2p_peers WHERE app_id = $1 AND endpoint_id = $2",
    )
    .bind::<BigInt, _>(app_id)
    .bind::<Text, _>(&endpoint_id)
    .get_result::<Coordinates>(database)
    .expect("the endpoint rendered by the screen must be registered for this app");
    mp_sdk_core::p2p::P2pPeerId {
        app_id,
        account_id: device.account_id,
        device_id: device.device_id,
        endpoint_id,
    }
}

struct NativeHostProbe {
    child: tokio::process::Child,
    input: tokio::process::ChildStdin,
    output: tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
}

impl NativeHostProbe {
    /// Starts an isolated SDK process and supplies ephemeral credentials over stdin.
    async fn start(program: &std::ffi::OsStr, args: &[&str], fixture: serde_json::Value) -> Self {
        use std::process::Stdio;
        use tokio::io::{AsyncBufReadExt, BufReader};

        let mut child = tokio::process::Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("start native SDK fixture");
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut probe = Self {
            child,
            input,
            output,
        };
        probe.write(fixture).await;
        probe
    }

    /// Sends one fixture command or its initial configuration.
    async fn write(&mut self, value: serde_json::Value) {
        use tokio::io::AsyncWriteExt;
        self.input
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }

    /// Awaits a structured receipt while skipping the test runner's progress lines.
    async fn read(&mut self, prefix: &str) -> String {
        use std::time::Duration;
        tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(line) = self.output.next_line().await.unwrap() {
                if let Some(receipt) = line.strip_prefix(prefix) {
                    return receipt.to_string();
                }
                if let Some(failure) = line.strip_prefix("BOUND_P2P_ERROR ") {
                    panic!("native SDK probe failed: {failure}");
                }
            }
            panic!("native SDK probe exited before publishing {prefix}");
        })
        .await
        .unwrap_or_else(|_| panic!("native SDK probe timed out waiting for {prefix}"))
    }

    /// Unbinds the SDK and waits for it to exit after its stale-handle checks.
    async fn finish(mut self) {
        use std::time::Duration;
        self.write(serde_json::json!({"action": "unbind"})).await;
        let status = tokio::time::timeout(Duration::from_secs(15), self.child.wait())
            .await
            .expect("native SDK fixture shutdown timed out")
            .unwrap();
        assert!(status.success());
    }
}

/// Checks real callbacks, physical bearer loss, resume and history through generated FFI.
async fn verify_bound_generated_im(
    (program, probe): (&std::ffi::OsStr, GeneratedImProbe),
    first: serde_json::Value,
    second: serde_json::Value,
    protocol: Option<&mp_server::messaging::protocol_server::ProtocolServer>,
    link: &InterruptedWssLink,
    (seed, tenant, app_id): (&mut PgConnection, Uuid, i64),
) {
    use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;
    use serde_json::{json, Value};
    use std::sync::Arc;

    let runtime = probe.runtime();
    let marker = |event| format!("{runtime}_IM_{event} ");
    let right_probe = probe.right();
    let right_runtime = right_probe.runtime();
    let right_marker = |event| format!("{right_runtime}_IM_{event} ");
    let ready = marker("READY");
    let sent = marker("SENT");
    let message = marker("MESSAGE");
    let developer = first["app_id"].as_str().unwrap().to_owned();
    let developer_auth = probe.developer_auth();
    let mut left = NativeHostProbe::start(program, &[], first).await;
    let left_grants = if developer_auth {
        let grants = left.read(&marker("DEVELOPER_AUTH")).await;
        Some(serde_json::from_str::<Vec<String>>(&grants).unwrap())
    } else {
        None
    };
    if probe.store() {
        left.read(&marker("STORE")).await;
    }
    left.read(&ready).await;
    let right_env = right_probe.program_env();
    let right_program = std::env::var_os(right_env)
        .unwrap_or_else(|| panic!("{right_env} must point to the receiving IM probe"));
    let mut right = NativeHostProbe::start(&right_program, &[], second).await;
    if let Some(left_grants) = left_grants {
        let grants = right.read(&right_marker("DEVELOPER_AUTH")).await;
        let right_grants = serde_json::from_str::<Vec<String>>(&grants).unwrap();
        verify_native_developer_grants(seed, tenant, &developer, [&left_grants, &right_grants]);
    }
    if probe.store() {
        right.read(&right_marker("STORE")).await;
    }
    right.read(&right_marker("READY")).await;
    let users = diesel::sql_query(
        "SELECT im_user_id FROM mp_im.user_map WHERE tenant_id = $1 ORDER BY im_user_id",
    )
    .bind::<SqlUuid, _>(tenant)
    .load::<ProtocolUserId>(seed)
    .unwrap();
    let [lo, hi] = users.as_slice() else {
        panic!("expected two independent accounts authenticated through Auth");
    };
    let conversation = format!("dm:{}:{}", lo.im_user_id, hi.im_user_id);
    let web_host = matches!(right_probe, GeneratedImProbe::WebHost);
    if web_host {
        right
            .write(json!({"action": "open", "conversation": conversation}))
            .await;
        right.read(&right_marker("OPENED")).await;
    }
    let consumer = protocol.map(|protocol| {
        protocol
            .updates_manager()
            .build_event_consumer()
            .unwrap()
            .with_push_delivery(Arc::new(ConnectionManagerPushBridge::new(
                protocol.message_server().clone(),
            )))
    });

    let command = |text: &str| {
        json!({
            "action": "send", "conversation": conversation, "id": Uuid::now_v7(), "text": text,
        })
    };
    left.write(command("left-online")).await;
    let first_seq: i64 = left.read(&sent).await.parse().unwrap();
    if let Some(consumer) = &consumer {
        assert!(consumer.consume_once_async(32).await > 0);
    }
    if web_host {
        right
            .write(json!({"action": "expect-message", "text": "left-online"}))
            .await;
    }
    let incoming: Value =
        serde_json::from_str(&right.read(&right_marker("MESSAGE")).await).unwrap();
    assert_eq!(
        incoming,
        json!({"conversation": conversation, "seq": first_seq, "text": "left-online"})
    );
    right.write(command("right-online")).await;
    let right_sent = right_marker("SENT");
    let second_seq: i64 = right.read(&right_sent).await.parse().unwrap();
    assert_eq!(second_seq, first_seq + 1);
    if let Some(consumer) = &consumer {
        assert!(consumer.consume_once_async(32).await > 0);
    }
    let incoming: Value = serde_json::from_str(&left.read(&message).await).unwrap();
    assert_eq!(
        incoming,
        json!({"conversation": conversation, "seq": second_seq, "text": "right-online"})
    );

    link.interrupt.cancel();
    left.read(&marker("OFFLINE")).await;
    for index in 1..=5 {
        right.write(command(&format!("offline-{index}"))).await;
        let received: i64 = right.read(&right_sent).await.parse().unwrap();
        assert_eq!(received, second_seq + index);
    }
    if let Some(consumer) = &consumer {
        assert!(consumer.consume_once_async(32).await > 0);
    }
    left.write(json!({"action": "reconnect"})).await;
    // The reader may receive catch-up callbacks before the connect call returns.
    for index in 1..=5 {
        let received: Value = serde_json::from_str(&left.read(&message).await).unwrap();
        assert_eq!(
            received,
            json!({
                "conversation": conversation, "seq": second_seq + index,
                "text": format!("offline-{index}"),
            })
        );
    }
    left.write(json!({"action": "history", "conversation": conversation}))
        .await;
    let history: Vec<i64> = serde_json::from_str(&left.read(&marker("HISTORY")).await).unwrap();
    assert_eq!(
        history,
        (second_seq + 1..=second_seq + 5).rev().collect::<Vec<_>>()
    );
    verify_message_journal(
        seed,
        tenant,
        app_id,
        &conversation,
        first_seq..=second_seq + 5,
    );
    let harmony_push_account = if matches!(probe, GeneratedImProbe::Harmony)
        && std::env::var_os("MP_TEST_HARMONY_DEMO_MODULE").is_none()
    {
        Some(
            verify_harmony_push_sdk(
                &mut left,
                (seed, tenant, app_id),
                [lo.im_user_id, hi.im_user_id],
            )
            .await,
        )
    } else {
        None
    };
    let push_recipient = match probe {
        GeneratedImProbe::SwiftHostDemo
            if std::env::var_os("MP_TEST_F7_IOS_PUSH_HARNESS").is_some() =>
        {
            Some((&mut right, &mut left, right_runtime, runtime, "ios"))
        }
        GeneratedImProbe::AndroidIos
            if std::env::var_os("MP_TEST_F7_ANDROID_PUSH_HARNESS").is_some() =>
        {
            Some((&mut left, &mut right, runtime, right_runtime, "android"))
        }
        GeneratedImProbe::Harmony if std::env::var_os("MP_TEST_HARMONY_DEMO_MODULE").is_some() => {
            Some((&mut left, &mut right, runtime, right_runtime, "harmony"))
        }
        _ => None,
    };
    if let Some((recipient, sender, recipient_runtime, sender_runtime, platform)) = push_recipient {
        let gateway = protocol.expect("the notification contract observes the local Wire2 gateway");
        let online_peer_count = || async {
            let server = gateway.message_server().read().await;
            let registry = server.online_registry();
            [lo.im_user_id, hi.im_user_id]
                .iter()
                .filter(|user| {
                    !registry
                        .normal_connections_for_user_for_app(**user, app_id)
                        .is_empty()
                })
                .count()
        };
        assert_eq!(online_peer_count().await, 2);
        recipient
            .write(json!({"action":"background-for-push"}))
            .await;
        recipient
            .read(&format!("{recipient_runtime}_IM_PUSH_BACKGROUNDED "))
            .await;
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            while online_peer_count().await != 1 {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the app entering the background must release its Wire2 connection");
        let previous = second_seq + 5;
        for index in 1..=5 {
            sender
                .write(command(&format!("{platform}-offline-{index}")))
                .await;
            let position: i64 = sender
                .read(&format!("{sender_runtime}_IM_SENT "))
                .await
                .parse()
                .unwrap();
            assert_eq!(position, previous + index);
        }
        if let Some(consumer) = &consumer {
            assert!(consumer.consume_once_async(32).await > 0);
        }
        let reference = native_push_reference(seed, tenant, app_id, lo.im_user_id, hi.im_user_id);
        recipient
            .write(json!({"action":"open-push", "session_ref": reference}))
            .await;
        let positions: Vec<i64> = serde_json::from_str(
            &recipient
                .read(&format!("{recipient_runtime}_IM_PUSH_OPENED "))
                .await,
        )
        .unwrap();
        assert_eq!(positions, (previous + 1..=previous + 5).collect::<Vec<_>>());
        assert_eq!(online_peer_count().await, 2);
        verify_message_journal(
            seed,
            tenant,
            app_id,
            &conversation,
            first_seq..=previous + 5,
        );
        let (receipt, event) = match platform {
            "harmony" => (
                "BOUND_HARMONY_PUSH_CONTROLLER_PASS".to_owned(),
                "notification_route",
            ),
            _ => (
                format!("BOUND_{}_PUSH_OPEN_PASS", platform.to_uppercase()),
                "notification_tap",
            ),
        };
        println!(
            "{receipt} backgrounded=1 {event}=1 history=5 first={} last={}",
            previous + 1,
            previous + 5
        );
    }
    if developer_auth {
        left.write(json!({"action": "revoke"})).await;
        left.read(&marker("AUTHORIZATION_REVOKED")).await;
        #[derive(QueryableByName)]
        struct R1Job {
            #[diesel(sql_type = BigInt)]
            count: i64,
        }
        let job = diesel::sql_query(
            "SELECT count(*) FROM mp_auth.revocation_job j
             JOIN mp_auth.consent c ON c.tenant_id = j.tenant_id
               AND c.user_id::text = j.scope->>'user_id'
               AND c.miniapp_id::text = j.scope->>'miniapp_id'
             WHERE j.tenant_id = $1 AND j.reason = 'consent_revoked' AND j.state = 'done'
               AND c.revoked_at IS NOT NULL AND c.revoked_by = 'user'",
        )
        .bind::<SqlUuid, _>(tenant)
        .get_result::<R1Job>(seed)
        .unwrap();
        assert_eq!(job.count, 1);
    }
    left.write(json!({"action": "logout", "conversation": conversation}))
        .await;
    if developer_auth {
        left.read(&marker("DEVELOPER_AUTH_CLOSED")).await;
        println!(
            "BOUND_{runtime}_DEVELOPER_AUTH_PASS hosts=2 grants=4 revocations=1 logout_closes=1"
        );
    }
    if probe.store() {
        left.read(&marker("STORE_CLOSED")).await;
        println!("BOUND_SWIFT_STORE_PASS hosts=2 logout_closes=1");
    }
    left.read(&marker("LOGOUT")).await;
    if let Some(account) = harmony_push_account {
        assert!(harmony_push_hashes(seed, tenant, app_id, account).is_empty());
        println!("BOUND_HARMONY_PUSH_SDK_PASS resolved=1 unknown=1 wrong_kind=1 rotated=1 logout_cleared=1");
    }
    left.finish().await;
    right.finish().await;
    let receipt = match probe {
        GeneratedImProbe::SwiftHostDemo => "SWIFT_HOST_DEMO",
        GeneratedImProbe::AndroidIos => "ANDROID_IOS",
        GeneratedImProbe::HarmonyWeb => "HARMONY_WEB",
        _ => runtime,
    };
    println!("BOUND_{receipt}_IM_PASS hosts=2 online=2 offline=5 history=5");
}

/// Resolves an actual private notification and rotates the Harmony device endpoint.
async fn verify_harmony_push_sdk(
    probe: &mut NativeHostProbe,
    (seed, tenant, app_id): (&mut PgConnection, Uuid, i64),
    [low, high]: [i64; 2],
) -> i64 {
    use serde_json::json;

    let session_ref = native_push_reference(seed, tenant, app_id, low, high);
    let unknown_ref = mp_kernel::ids::PublicIdKind::ImConversation.encode(Uuid::now_v7().as_u128());
    probe
        .write(json!({
            "action": "verify-push",
            "session_ref": session_ref,
            "unknown_ref": unknown_ref,
            "participants": [low.to_string(), high.to_string()],
            "token": format!("harmony-fixture-{}", Uuid::now_v7()),
        }))
        .await;
    assert_eq!(
        probe.read("HARMONY_NAPI_IM_PUSH_API ").await,
        "true",
        "Harmony AppImClient must expose registration and private notification lookup"
    );
    let account = probe
        .read("HARMONY_NAPI_IM_PUSH_REGISTERED ")
        .await
        .parse::<i64>()
        .unwrap();
    assert!([low, high].contains(&account));
    let initial = harmony_push_hashes(seed, tenant, app_id, account);
    assert_eq!(initial.len(), 1);

    probe
        .write(json!({
            "action": "rotate-push",
            "token": format!("harmony-fixture-{}", Uuid::now_v7()),
        }))
        .await;
    probe.read("HARMONY_NAPI_IM_PUSH_ROTATED ").await;
    let rotated = harmony_push_hashes(seed, tenant, app_id, account);
    assert_eq!(rotated.len(), 1);
    assert_ne!(rotated, initial);
    account
}

/// Reads only endpoint hashes to verify durable ownership without exposing the device token.
fn harmony_push_hashes(
    seed: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    user: i64,
) -> Vec<String> {
    #[derive(QueryableByName)]
    struct TokenHash {
        #[diesel(sql_type = Text)]
        token_hash: String,
    }
    diesel::sql_query(
        "SELECT token_hash FROM ab_im.device_token_endpoint_owners
         WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND token_type = 13",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(user)
    .load::<TokenHash>(seed)
    .unwrap()
    .into_iter()
    .map(|row| row.token_hash)
    .collect()
}

/// Reads the opaque notification reference from the actual committed private conversation.
fn native_push_reference(
    seed: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    low_user: i64,
    high_user: i64,
) -> String {
    #[derive(QueryableByName)]
    struct NotificationReference {
        #[diesel(sql_type = SqlUuid)]
        push_ref: Uuid,
    }
    let row = diesel::sql_query(
        "SELECT push_ref FROM ab_im.im_conversations
         WHERE tenant_id = $1 AND app_id = $2 AND user_lo = $3 AND user_hi = $4",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(low_user)
    .bind::<BigInt, _>(high_user)
    .get_result::<NotificationReference>(seed)
    .unwrap();
    mp_kernel::ids::PublicIdKind::ImConversation.encode(row.push_ref.as_u128())
}

/// Correlates the SDK receipts and replay with the gateway's durable message positions.
fn verify_message_journal(
    seed: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    conversation: &str,
    expected: std::ops::RangeInclusive<i64>,
) {
    #[derive(QueryableByName)]
    struct MessagePosition {
        #[diesel(sql_type = BigInt)]
        conv_seq: i64,
    }

    let rows = diesel::sql_query(
        "SELECT conv_seq FROM ab_im.im_messages
         WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3
         ORDER BY conv_seq",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(app_id)
    .bind::<Text, _>(conversation)
    .load::<MessagePosition>(seed)
    .unwrap();
    let positions = rows.iter().map(|row| row.conv_seq).collect::<Vec<_>>();
    let (first, last) = (*expected.start(), *expected.end());
    assert_eq!(positions, expected.collect::<Vec<_>>());
    println!(
        "BOUND_IM_MESSAGE_JOURNAL_PASS rows={} first={first} last={last}",
        positions.len()
    );
}

/// Matches each native verifier's public S256 challenge against the actual issuer rows.
fn verify_native_developer_grants(
    seed: &mut PgConnection,
    tenant: Uuid,
    developer: &str,
    challenges: [&[String]; 2],
) {
    #[derive(QueryableByName)]
    struct Grant {
        #[diesel(sql_type = Text)]
        code_challenge: String,
        #[diesel(sql_type = diesel::sql_types::Array<Text>)]
        scopes: Vec<String>,
        #[diesel(sql_type = SqlUuid)]
        user_id: Uuid,
    }
    let rows = diesel::sql_query(
        "SELECT code_challenge, scopes, user_id FROM mp_auth.authorization_code
         WHERE tenant_id = $1 AND client_id = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(developer)
    .load::<Grant>(seed)
    .unwrap();
    assert_eq!(rows.len(), 4);
    let users = challenges.map(|challenges| {
        let [login, authorize] = challenges else {
            panic!("expected one login and one developer grant");
        };
        let login = rows
            .iter()
            .find(|row| &row.code_challenge == login)
            .unwrap();
        let authorize = rows
            .iter()
            .find(|row| &row.code_challenge == authorize)
            .unwrap();
        assert_eq!(login.scopes, ["openid"]);
        assert_eq!(authorize.scopes, ["im.session"]);
        assert_eq!(login.user_id, authorize.user_id);
        login.user_id
    });
    assert_ne!(users[0], users[1]);
}

/// Verifies the gateway only persists valid proofs and updates the device certificate on renewal.
async fn verify_sdk_peer_registration(
    bound: &mp_sdk_core::app_session::AppSession,
    other: &mp_sdk_core::app_session::AppSession,
    seed: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    publish_foreign_key: &std::sync::atomic::AtomicBool,
    durability_gateway: Option<&mp_server::messaging::protocol_server::ProtocolServer>,
) {
    use diesel::sql_types::Text;
    use im_protocol::protocol::P2pEndpointInfo;

    #[derive(QueryableByName)]
    struct Registration {
        #[diesel(sql_type = Text)]
        endpoint_id: String,
        #[diesel(sql_type = Text)]
        certificate: String,
    }
    let caller = platform_push_owner((tenant, app_id), &Box::pin(bound.im()).await.unwrap()).owner;
    let stored = |connection: &mut PgConnection| {
        diesel::sql_query(
            "SELECT p.endpoint_id::text, c.certificate
             FROM ab_im.p2p_peers p JOIN ab_im.p2p_call_certificates c
             USING (tenant_id, app_id, account_id, device_id)
             WHERE p.tenant_id = $1 AND p.app_id = $2 AND p.account_id = $3",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(caller.user_id)
        .get_result::<Registration>(connection)
        .unwrap()
    };
    let endpoint = |id: &str| P2pEndpointInfo {
        endpoint_id: id.into(),
        endpoint_ticket: "test-native-peer-ticket".into(),
        ..Default::default()
    };

    let local = bound.p2p().unwrap();
    let remote = other.p2p().unwrap();
    assert!(Box::pin(remote.discover()).await.unwrap().is_empty());
    bound
        .p2p_certificate_identity()
        .await
        .expect("current platform device and issuer key");
    publish_foreign_key.store(true, std::sync::atomic::Ordering::SeqCst);
    let wrong_issuer = match bound.p2p_certificate_identity().await {
        Ok(_) => {
            panic!("the existing certificate must be rejected when its issuer key is withdrawn")
        }
        Err(error) => error,
    };
    assert!(
        matches!(
            wrong_issuer.diagnostic,
            mp_sdk_core::SdkErrorKind::AuthenticationError(_)
        ),
        "issuer rejection must use the host authentication diagnostic, got {:?}",
        wrong_issuer.diagnostic
    );
    publish_foreign_key.store(false, std::sync::atomic::Ordering::SeqCst);
    bound
        .p2p_certificate_identity()
        .await
        .expect("restoring the current issuer key makes the existing certificate usable again");
    assert!(matches!(
        bound.register_p2p_endpoint(endpoint(""), 60).await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        })
    ));
    let registered = bound
        .register_p2p_endpoint(endpoint("bound-peer"), 60)
        .await
        .unwrap();
    assert_eq!(registered.endpoint_id, "bound-peer");
    let initial = stored(seed);
    assert_eq!(initial.endpoint_id, "bound-peer");
    assert_eq!(
        bound
            .register_p2p_endpoint(endpoint("tampered-peer"), 60)
            .await
            .unwrap_err()
            .error_code(),
        2
    );
    let preserved = stored(seed);
    assert_eq!(preserved.endpoint_id, initial.endpoint_id);
    assert!(preserved.certificate == initial.certificate);

    let renewal = bound
        .register_p2p_endpoint(endpoint("renewed-peer"), 60)
        .await
        .unwrap();
    assert_eq!(renewal.endpoint_id, "renewed-peer");
    let renewed = stored(seed);
    assert_eq!(renewed.endpoint_id, "renewed-peer");
    assert!(renewed.certificate != initial.certificate);
    assert!(Box::pin(local.discover()).await.unwrap().is_empty());
    let listed = Box::pin(remote.discover()).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id.app_id, app_id);
    assert_eq!(listed[0].id.endpoint_id, "renewed-peer");
    assert!(!listed[0].same_user);

    if let Some(gateway) = durability_gateway {
        Box::pin(verify_sdk_durable_offline_call(
            gateway,
            bound,
            other,
            seed,
            (tenant, app_id),
        ))
        .await;
    }

    diesel::sql_query(
        "INSERT INTO mp_saas.tenant_settings (tenant_id, auth_policy)
         VALUES ($1, '{\"disabled_scopes\":[\"p2p\"]}')
         ON CONFLICT (tenant_id) DO UPDATE SET auth_policy = EXCLUDED.auth_policy",
    )
    .bind::<SqlUuid, _>(tenant)
    .execute(seed)
    .unwrap();
    let im = bound.im().await.unwrap();
    assert_eq!(
        bound
            .register_p2p_endpoint(endpoint("policy-denied-peer"), 60)
            .await
            .unwrap_err()
            .error_code(),
        9012
    );
    assert_eq!(
        bound
            .p2p_certificate_identity()
            .await
            .err()
            .unwrap()
            .error_code(),
        9012
    );
    assert!(im.runtime().is_ok());
    assert_eq!(stored(seed).endpoint_id, "renewed-peer");
    assert_eq!(
        Box::pin(remote.discover()).await.unwrap_err().error_code(),
        2
    );
}

/// Reads persisted wire data directly, so SDK cache hits cannot hide an unavailable RPC.
#[cfg(feature = "scylla-backend")]
async fn verify_scylla_envelope_reads(
    sender: &mp_sdk_core::im::app_runtime::AppImSession,
    recipient: &mp_sdk_core::im::app_runtime::AppImSession,
    database: &mut PgConnection,
    scope: (Uuid, i64),
) {
    use im_protocol::protocol::{
        input_dialog_peer, input_peer, message_content, message_envelope, ApiMethodId,
        ConversationKind, ConversationRef, InputDialogPeer, InputDialogPeerCtor, InputPeer,
        InputPeerUserCtor, MessageContent, MessageEnvelope, MessagesGetHistoryRequest,
        MessagesGetHistoryResponse, MessagesGetPeerDialogsRequest, MessagesGetPeerDialogsResponse,
        MessagesReadHistoryRequest, MessagesReadHistoryResponse, TextContent,
    };
    use mp_kernel::ids::PublicIdKind;
    use mp_sdk_core::im::group::{ProtocolClientRpcTransport, SessionRpcTransport};
    use prost::Message;

    #[derive(QueryableByName)]
    struct PushRef {
        #[diesel(sql_type = SqlUuid)]
        id: Uuid,
    }

    let sender_id = platform_push_owner(scope, sender).owner.user_id;
    let recipient_id = platform_push_owner(scope, recipient).owner.user_id;
    let conversation = ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: sender_id.min(recipient_id),
        user_hi: sender_id.max(recipient_id),
        ..Default::default()
    };
    let sent = sender
        .send(im_protocol::protocol::MessagesSendRequest {
            envelopes: ["history-first", "history-last"]
                .into_iter()
                .enumerate()
                .map(|(index, text)| MessageEnvelope {
                    version: 1,
                    random_id: 7001 + index as i64,
                    conversation: Some(conversation.clone()),
                    payload: Some(message_envelope::Payload::Plain(MessageContent {
                        kind: Some(message_content::Kind::Text(TextContent {
                            text: text.into(),
                            ..Default::default()
                        })),
                        ..Default::default()
                    })),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
        .await
        .unwrap();
    let [first, last] = sent.results.as_slice() else {
        panic!("expected two upstream send receipts");
    };
    let first = first.key.as_ref().unwrap().conv_seq;
    let last = last.key.as_ref().unwrap().conv_seq;
    let transport = ProtocolClientRpcTransport::from_runtime(recipient.runtime().unwrap());
    let legacy = transport
        .call_with_response(ApiMethodId::ApiMessagesGethistory as i32, Vec::new())
        .await
        .unwrap_err();
    assert!(legacy.to_string().contains("peer is required"));
    let history = MessagesGetHistoryRequest {
        conversation: Some(conversation.clone()),
        before_conv_seq: last,
        limit: 1,
        ..Default::default()
    };
    let bytes = transport
        .call_with_response(
            ApiMethodId::ApiMessagesGethistory as i32,
            history.encode_to_vec(),
        )
        .await
        .expect("canonical history must read the committed page from PostgreSQL");
    let page = MessagesGetHistoryResponse::decode(bytes.as_slice()).unwrap();
    assert_eq!(page.top_conv_seq, last);
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].key.as_ref().unwrap().conv_seq, first);

    let reference = diesel::sql_query(
        "SELECT push_ref AS id FROM ab_im.im_conversations
         WHERE tenant_id = $1 AND app_id = $2 AND user_lo = $3 AND user_hi = $4",
    )
    .bind::<SqlUuid, _>(scope.0)
    .bind::<BigInt, _>(scope.1)
    .bind::<BigInt, _>(conversation.user_lo)
    .bind::<BigInt, _>(conversation.user_hi)
    .get_result::<PushRef>(database)
    .unwrap();
    let notification = MessagesGetPeerDialogsRequest {
        session_ref: Some(PublicIdKind::ImConversation.encode(reference.id.as_u128())),
        ..Default::default()
    };
    let peer = MessagesGetPeerDialogsRequest {
        peers: vec![InputDialogPeer {
            kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                InputDialogPeerCtor {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                            user_id: sender_id,
                            app_id: Some(scope.1),
                            ..Default::default()
                        })),
                    }),
                },
            )),
        }],
        ..Default::default()
    };
    for selection in [&notification, &peer] {
        let bytes = transport
            .call_with_response(
                ApiMethodId::ApiMessagesGetpeerdialogs as i32,
                selection.encode_to_vec(),
            )
            .await
            .unwrap();
        let snapshot = MessagesGetPeerDialogsResponse::decode(bytes.as_slice()).unwrap();
        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(snapshot.items[0].conversation.as_ref(), Some(&conversation));
        assert_eq!(snapshot.items[0].top_conv_seq, last);
        assert_eq!(snapshot.items[0].unread_count, 2);
    }

    let read = MessagesReadHistoryRequest {
        conversation: Some(conversation),
        max_conv_seq: last,
        ..Default::default()
    };
    let bytes = transport
        .call_with_response(
            ApiMethodId::ApiMessagesReadhistory as i32,
            read.encode_to_vec(),
        )
        .await
        .unwrap();
    assert!(MessagesReadHistoryResponse::decode(bytes.as_slice())
        .unwrap()
        .result
        .is_some());
    let bytes = transport
        .call_with_response(
            ApiMethodId::ApiMessagesGetpeerdialogs as i32,
            notification.encode_to_vec(),
        )
        .await
        .unwrap();
    let snapshot = MessagesGetPeerDialogsResponse::decode(bytes.as_slice()).unwrap();
    assert_eq!(snapshot.items[0].read_inbox_max_conv_seq, last);
    assert_eq!(snapshot.items[0].unread_count, 0);
}

/// Sends an authenticated offline offer and verifies its state and mailbox on a new DB connection.
async fn verify_sdk_durable_offline_call(
    gateway: &mp_server::messaging::protocol_server::ProtocolServer,
    sender: &mp_sdk_core::app_session::AppSession,
    recipient: &mp_sdk_core::app_session::AppSession,
    seed: &mut PgConnection,
    scope: (Uuid, i64),
) {
    use diesel::sql_types::Text;
    use im_protocol::protocol::{
        ApiMethodId, P2pCallDeviceTarget, P2pCallRequestRequest, P2pCallRequestResponse,
        P2pCallSignal, P2pDevicePeer, P2pEndpointInfo, P2pPayloadTypeValue, P2pRouteValue,
    };
    use mp_sdk_core::im::group::{ProtocolClientRpcTransport, SessionRpcTransport};
    use prost::Message;

    #[derive(QueryableByName)]
    struct CallState {
        #[diesel(sql_type = Text)]
        state: String,
    }

    recipient
        .register_p2p_endpoint(
            P2pEndpointInfo {
                endpoint_id: "durable-call-recipient".into(),
                endpoint_ticket: "test-native-peer-ticket".into(),
                ..Default::default()
            },
            60,
        )
        .await
        .unwrap();
    let sender_im = sender.im().await.unwrap();
    let recipient_im = recipient.im().await.unwrap();
    let caller = platform_push_owner(scope, &sender_im).owner;
    let target = platform_push_owner(scope, &recipient_im).owner;
    recipient_im.disconnect().await.unwrap();
    let (tenant, app_id) = scope;
    let server = gateway.message_server();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let server = server.read().await;
            if !mp_im::p2p::call::socket::is_call_device_online(
                &server,
                app_id,
                target.user_id,
                target.device_id,
            ) {
                break;
            }
            drop(server);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("recipient stops accepting live call signals");

    let call_id = "scylla-authority-offline-call";
    let request = P2pCallRequestRequest {
        app_id,
        call_id: call_id.into(),
        caller_account_id: caller.user_id,
        caller_device_id: caller.device_id,
        targets: vec![P2pCallDeviceTarget {
            peer: Some(P2pDevicePeer {
                app_id,
                account_id: target.user_id,
                device_id: target.device_id,
                ..Default::default()
            }),
            ..Default::default()
        }],
        encrypted_offer: vec![0xb1, 0x0d, 0xf0, 0x17],
    };
    let transport = ProtocolClientRpcTransport::from_runtime(sender_im.runtime().unwrap());
    let bytes = transport
        .call_with_response(
            ApiMethodId::ApiP2pCallrequest as i32,
            request.encode_to_vec(),
        )
        .await
        .unwrap();
    let response = P2pCallRequestResponse::decode(bytes.as_slice()).unwrap();
    assert!(response.success);
    let [delivery] = response.delivery_acks.as_slice() else {
        panic!("expected one delivery receipt");
    };
    assert_eq!(delivery.route, P2pRouteValue::P2pRouteMailbox as i32);
    let persisted = diesel::sql_query(
        "SELECT state FROM ab_im.p2p_call_states WHERE tenant_id = $1 AND app_id = $2 AND call_id = $3",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(app_id)
    .bind::<Text, _>(call_id)
    .get_result::<CallState>(seed)
    .unwrap();
    assert_eq!(persisted.state, "ringing");
    let count = diesel::sql_query(
        "SELECT count(*) AS total FROM ab_im.p2p_mailbox_items
         WHERE tenant_id = $1 AND app_id = $2 AND target_account_id = $3 AND target_device_id = $4",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(target.user_id)
    .bind::<BigInt, _>(target.device_id)
    .get_result::<AllocationCount>(seed)
    .unwrap();
    assert_eq!(count.total, 1);

    let remote = recipient.p2p().unwrap();
    let batch = Box::pin(remote.mailbox_sync(None)).await.unwrap();
    let [item] = batch.items() else {
        panic!("expected one offline invitation after reconnect");
    };
    assert_eq!(
        item.payload_type,
        P2pPayloadTypeValue::P2pPayloadCallSignal as i32
    );
    let signal = P2pCallSignal::decode(item.encrypted_payload.as_slice()).unwrap();
    assert_eq!(signal.call_id, call_id);
    assert_eq!(signal.encrypted_signal, request.encrypted_offer);
    assert_eq!(
        batch.acknowledge().await.unwrap().deleted_item_ids,
        [item.item_id.clone()]
    );
    assert!(Box::pin(remote.mailbox_sync(None))
        .await
        .unwrap()
        .items()
        .is_empty());
}

/// Admits the SDK to the PostgreSQL device seeded by the IM gateway fixture.
#[derive(Clone)]
struct AppImBindingFixture {
    app_id: String,
    user_ref: String,
    device_ref: String,
    session: String,
    manifest: String,
    ticket: String,
    p2p_enabled: bool,
    store_enabled: bool,
    request_port: Option<u16>,
    verifying_key: ed25519_dalek::VerifyingKey,
}

impl AppImBindingFixture {
    /// Builds launch and binding responses around a real database device session.
    fn new(
        app_id: &str,
        user: Uuid,
        device: Uuid,
        session: &str,
        signer: &ed25519_dalek::SigningKey,
    ) -> Self {
        use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};

        Self {
            app_id: app_id.to_owned(),
            user_ref: PublicIdKind::EndUser.encode(user.as_u128()),
            device_ref: PublicIdKind::DeviceKey.encode(device.as_u128()),
            session: session.to_owned(),
            manifest: OpaqueToken::generate(TokenPrefix::Manifest)
                .unwrap()
                .expose()
                .to_owned(),
            ticket: OpaqueToken::generate(TokenPrefix::LaunchTicket)
                .unwrap()
                .expose()
                .to_owned(),
            p2p_enabled: false,
            store_enabled: false,
            request_port: None,
            verifying_key: signer.verifying_key(),
        }
    }

    /// Provides distribution and device-signing responses before the real OAuth scope.
    fn mount(
        cfg: &mut actix_web::web::ServiceConfig,
        devices: &std::sync::Arc<std::collections::HashMap<String, Self>>,
    ) {
        use actix_web::{web, HttpResponse};
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        use chrono::{Duration, Utc};
        use serde_json::{json, Value};

        for path in [
            "/v1/dist/device:register",
            "/v1/dist/launch:check",
            "/oauth2/device:challenge",
        ] {
            let devices = devices.clone();
            cfg.route(path, web::post().to(move |request: actix_web::HttpRequest| {
                let device = Self::for_request(&devices, &request);
                async move {
                    let data = match path {
                        "/v1/dist/device:register" => json!({
                    "device_key_ref": device.device_ref, "manifest_token": device.manifest,
                    "manifest_token_expires_at": (Utc::now() + Duration::days(30)).to_rfc3339()
                        }),
                        "/v1/dist/launch:check" => {
                            let mut capabilities = vec!["im"];
                            if device.p2p_enabled {
                                capabilities.push("p2p");
                            }
                            if device.store_enabled {
                                capabilities.push("store");
                            }
                            let mut request_domains = Vec::new();
                            if let Some(port) = device.request_port {
                                capabilities.push("request");
                                request_domains.push(format!("localhost:{port}"));
                            }
                            json!({
                                "allowed": true, "app_id": device.app_id, "launch_ticket": device.ticket,
                                "ticket_expires_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
                                "path": "pages/index", "capabilities": capabilities, "scopes": ["im.session"],
                                "allowed_domains": {"request": request_domains, "upload": [], "download": [], "socket": []}
                            })
                        }
                        _ => json!({"challenge":URL_SAFE_NO_PAD.encode([0x77; 32]), "expires_in":60}),
                    };
                    HttpResponse::Ok().json(json!({"code": 0, "data": data}))
                }
            }));
        }
        let devices = devices.clone();
        cfg.route(
            "/oauth2/device:session",
            web::post().to(
                move |http: actix_web::HttpRequest, request: web::Json<Value>| {
                    let device = Self::for_request(&devices, &http);
                    async move {
                        let mut input = vec![0x77; 32];
                        input.extend_from_slice(b"https://127.0.0.1");
                        let proof = URL_SAFE_NO_PAD
                            .decode(request["signature"].as_str().unwrap())
                            .unwrap();
                        device
                            .verifying_key
                            .verify_strict(
                                &input,
                                &ed25519_dalek::Signature::from_slice(&proof).unwrap(),
                            )
                            .unwrap();
                        HttpResponse::Ok().json(json!({"code":0, "data":{
                    "device_session":device.session, "user_ref":device.user_ref, "expires_in":86400
                }}))
                    }
                },
            ),
        );
    }

    /// Routes only the SDK's IM proof exchange to the exported Auth process.
    fn forward_credentials(cfg: &mut actix_web::web::ServiceConfig, endpoint: String) {
        use actix_web::{error::ErrorBadGateway, http::header, web, HttpRequest, HttpResponse};

        let client = awc::Client::default();
        cfg.route(
            "/oauth2/im:credentials",
            web::post().to(move |request: HttpRequest, body: web::Bytes| {
                let mut outgoing = client.post(&endpoint);
                for name in [
                    "authorization",
                    "content-type",
                    "x-sdk-version",
                    "x-device-session",
                    "x-wire2-device-key",
                    "x-wire2-device-proof",
                ] {
                    if let Some(value) = request.headers().get(name) {
                        outgoing = outgoing.insert_header((name, value.clone()));
                    }
                }
                async move {
                    let mut response = outgoing
                        .send_body(body)
                        .await
                        .map_err(|_| ErrorBadGateway("packaged Auth credential exchange failed"))?;
                    let mut reply = HttpResponse::build(response.status());
                    if let Some(content_type) = response.headers().get(header::CONTENT_TYPE) {
                        reply.insert_header((header::CONTENT_TYPE, content_type.clone()));
                    }
                    let body = response
                        .body()
                        .await
                        .map_err(|_| ErrorBadGateway("cannot read packaged Auth response"))?;
                    Ok::<_, actix_web::Error>(reply.body(body))
                }
            }),
        );
    }

    /// Selects the fixture device from the SDK instance's signed request.
    fn for_request(
        devices: &std::collections::HashMap<String, Self>,
        request: &actix_web::HttpRequest,
    ) -> Self {
        devices[request
            .headers()
            .get("x-host-key")
            .unwrap()
            .to_str()
            .unwrap()]
        .clone()
    }
}
