//! Actual Noise-bound RPC dispatch and restricted PostgreSQL group controller contracts.

use super::{connection, group_state_footprint, scope, Scalar};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, CustomizeConnection, Pool},
    sql_types::{BigInt, Text},
    PgConnection, RunQueryDsl,
};
use im_protocol::wire2::{
    channel::now_us,
    control::{ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2},
    ClientEndpoint, ClientHandshakeConfig, SealingConnection, ServerEvent, ServerKeySet,
    TransportKind,
};
use im_protocol::{
    protocol::{
        api_response, input_user, ApiMethodId, ApiRequest, ApiResponse, ConversationKind,
        InputUser, InputUserCtor, MessagesCreateChatRequest, MessagesCreateChatResponse,
    },
    server::{InMemoryServerStorage, MessageServer, ServerConfig, ServerKeyManager},
};
use mp_im::{
    protocol::{
        auth_scope::AuthSessionScope, group_create::create_chat_handler,
        websocket::WsOutboundConnection, Wire2EnvelopeHost, Wire2Gateway,
    },
    updates::config::UpdatesConfig,
};
use prost::Message;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;
use uuid::Uuid;

#[path = "attachment.rs"]
mod attachment;

#[path = "reaction.rs"]
mod reaction;

/// The negotiated query never falls through into legacy data on an unnegotiated connection.
#[tokio::test]
async fn should_keep_current_group_queries_unavailable_to_legacy_dispatch() {
    use im_protocol::{server::rpc::RpcCancellationToken, ProtocolError, RpcContext};
    use mp_im::protocol::group_read::get_full_chat_handler;
    // given
    let handler = get_full_chat_handler(restricted_pool());
    let actor = scope();
    let context = RpcContext::builder()
        .connection_id("legacy-group-query".into())
        .session_id(actor.protocol_session_id)
        .device_id(actor.device_id)
        .user_id(Some(actor.user_id))
        .app_id(Some(actor.app_id))
        .auth_session_id(Some(actor.auth_session_id.to_string()))
        .tenant_id(Some(actor.tenant_id.to_string()))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesGetfullchat as i32)
        .build();
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    // when
    let result = handler
        .handle_async(&context, &[0xff], RpcCancellationToken::default())
        .await;
    // then
    assert!(
        matches!(result,Err(ProtocolError::RpcError{code:501,message}) if message=="GROUP_VIEW_V2_NOT_NEGOTIATED")
    );
    assert!(matches!(
        handler.handle(&context, &[]),
        Err(ProtocolError::InternalError(_))
    ));
    assert!(handler.supports_async_dispatch());
    assert_eq!(handler.timeout(), Duration::from_secs(5));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetfullchat as i32
    );
    assert_eq!(group_state_footprint(&mut observer), before);
}

/// Unready, malformed, unavailable and failed reads expose only bounded public errors and never write state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_reject_unready_or_unavailable_current_group_queries_without_leaking_private_details(
) {
    use im_protocol::protocol::MessagesGetFullChatRequest;
    use mp_im::{groups::create_group, protocol::group_read::get_full_chat_handler};
    // given
    let pool = restricted_pool();
    let group = create_group(
        &mut pool.get().unwrap(),
        &scope(),
        "查询门禁",
        &[9007199254740994],
    )
    .unwrap();
    let (mut server, actor) = bound_server(pool.clone()).await;
    server
        .rpc_server_mut()
        .register_handler(get_full_chat_handler(pool));
    let params = MessagesGetFullChatRequest { chat_id: group.id }.encode_to_vec();
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    // when / then
    expect_error(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesGetfullchat,
            1000,
            params.clone(),
        )
        .await,
        428,
        "SYNC_BASELINE_REQUIRED",
    );
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            1001,
            Vec::new()
        )
        .await
        .success
    );
    for (index, (wire, code, reason)) in [
        (vec![0xff], 400, "GROUP_VIEW_INVALID"),
        (
            MessagesGetFullChatRequest { chat_id: 0 }.encode_to_vec(),
            400,
            "GROUP_ID_INVALID",
        ),
        (
            MessagesGetFullChatRequest { chat_id: -1 }.encode_to_vec(),
            400,
            "GROUP_ID_INVALID",
        ),
        (
            MessagesGetFullChatRequest { chat_id: i64::MAX }.encode_to_vec(),
            404,
            "GROUP_NOT_AVAILABLE",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        expect_error(
            invoke(
                &server,
                &actor,
                ApiMethodId::ApiMessagesGetfullchat,
                1010 + index as i64,
                wire,
            )
            .await,
            code,
            reason,
        );
        assert_eq!(group_state_footprint(&mut observer), before);
    }
    observer
        .batch_execute("ALTER TABLE ab_im.chats RENAME TO group_query_private_failure")
        .unwrap();
    let failed = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesGetfullchat,
        1020,
        params.clone(),
    )
    .await;
    observer
        .batch_execute("ALTER TABLE ab_im.group_query_private_failure RENAME TO chats")
        .unwrap();
    expect_error(failed, 503, "GROUP_VIEW_UNAVAILABLE");
    assert_eq!(group_state_footprint(&mut observer), before);
    diesel::sql_query(
        "DELETE FROM ab_im.chat_participants WHERE app_id=$1 AND chat_id=$2 AND user_id=$3",
    )
    .bind::<BigInt, _>(actor.app_id)
    .bind::<BigInt, _>(group.id)
    .bind::<BigInt, _>(actor.user_id)
    .execute(&mut observer)
    .unwrap();
    let removed = group_state_footprint(&mut observer);
    expect_error(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesGetfullchat,
            1021,
            params.clone(),
        )
        .await,
        404,
        "GROUP_NOT_AVAILABLE",
    );
    assert_eq!(group_state_footprint(&mut observer), removed);
    let removed_baseline=diesel::sql_query("DELETE FROM ab_im.im_sync_sessions WHERE app_id=$1 AND user_id=$2 AND device_id=$3 AND auth_session_id=$4::uuid")
        .bind::<BigInt,_>(actor.app_id).bind::<BigInt,_>(actor.user_id).bind::<BigInt,_>(actor.device_id).bind::<Text,_>(actor.auth_session_id.to_string()).execute(&mut observer).unwrap();
    assert_eq!(removed_baseline, 1);
    expect_error(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesGetfullchat,
            1022,
            params,
        )
        .await,
        428,
        "SYNC_BASELINE_REQUIRED",
    );
    assert_eq!(group_state_footprint(&mut observer), removed);
}

/// The serving assembler must expose current details as a read without running mutation quota or publication.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_query_current_group_through_the_serving_gateway_without_mutation_side_effects() {
    use im_protocol::protocol::{
        chat, messages_chat_full, MessagesGetFullChatRequest, MessagesGetFullChatResponse,
    };
    use im_protocol::server::session_auth::Wire2SessionAuth;
    use mp_im::{
        groups::create_group,
        protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
    };
    // given
    let pool = restricted_pool();
    let group = create_group(
        &mut pool.get().unwrap(),
        &scope(),
        "正式查询",
        &[9007199254740994],
    )
    .unwrap();
    let (server, actor) = bound_server(pool.clone()).await;
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool,
        UpdatesConfig::default(),
        |_| panic!("a group query must not check mutation quota"),
        |_| panic!("a group query must not publish"),
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            900,
            Vec::new()
        )
        .await
        .success
    );
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    // when
    let result = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesGetfullchat,
        901,
        MessagesGetFullChatRequest { chat_id: group.id }.encode_to_vec(),
    )
    .await;
    // then
    assert!(result.success, "{result:?}");
    let Some(api_response::Result::Data(data)) = result.result else {
        panic!("current group result required");
    };
    let response = MessagesGetFullChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(
        (response.revision, response.member_revision),
        (Some(0), Some(1))
    );
    let Some(messages_chat_full::Kind::MessagesChatFull(body)) = response.result.unwrap().kind
    else {
        panic!("current group body required");
    };
    let Some(chat::Kind::Chat(summary)) = body.chats[0].kind.as_ref() else {
        panic!("group summary required");
    };
    assert_eq!(summary.title, "正式查询");
    assert_eq!(summary.creator, Some(true));
    assert_eq!(group_state_footprint(&mut observer), before);
}

/// The query returns the current roles, exact versions and stored provenance instead of the creation snapshot.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_query_current_group_details_with_exact_versions_and_stored_member_provenance() {
    use im_protocol::protocol::{
        chat, chat_admin_rights, chat_full, chat_participant, chat_participants,
        messages_chat_full, MessagesGetFullChatRequest, MessagesGetFullChatResponse,
    };
    use mp_im::{groups::create_group_once, protocol::group_read::get_full_chat_handler};
    // given
    let pool = restricted_pool();
    let actor = scope();
    let created = create_group_once(
        &mut pool.get().unwrap(),
        &actor,
        Uuid::new_v4(),
        "原始群",
        &[9007199254740994],
    )
    .unwrap();
    let mut observer = connection();
    diesel::sql_query("UPDATE ab_im.chats SET title='当前资料',about='当前群简介',created_at=to_timestamp(1710000000),revision=9007199254740993,member_revision=9007199254740995 WHERE app_id=$1 AND id=$2")
        .bind::<BigInt,_>(actor.app_id).bind::<BigInt,_>(created.group.id).execute(&mut observer).unwrap();
    diesel::sql_query("UPDATE ab_im.chat_participants SET role='admin',admin_rights=48,inviter_id=9007199254740995,joined_at=to_timestamp(1710000010) WHERE app_id=$1 AND chat_id=$2 AND user_id=9007199254740994")
        .bind::<BigInt,_>(actor.app_id).bind::<BigInt,_>(created.group.id).execute(&mut observer).unwrap();
    let member = AuthSessionScope {
        user_id: 9007199254740994,
        ..scope()
    };
    let (mut server, member) = bound_server_for_query(pool.clone(), member).await;
    server
        .rpc_server_mut()
        .register_handler(get_full_chat_handler(pool));
    assert!(
        invoke(
            &server,
            &member,
            ApiMethodId::ApiUpdatesGetstate,
            800,
            Vec::new()
        )
        .await
        .success
    );
    let before = group_state_footprint(&mut observer);
    // when
    let response = invoke(
        &server,
        &member,
        ApiMethodId::ApiMessagesGetfullchat,
        801,
        MessagesGetFullChatRequest {
            chat_id: created.group.id,
        }
        .encode_to_vec(),
    )
    .await;
    // then
    assert!(response.success, "{response:?}");
    let Some(api_response::Result::Data(data)) = response.result else {
        panic!("group query data required");
    };
    let response = MessagesGetFullChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(
        (response.revision, response.member_revision),
        (Some(9007199254740993), Some(9007199254740995))
    );
    let Some(messages_chat_full::Kind::MessagesChatFull(body)) = response.result.unwrap().kind
    else {
        panic!("full group required");
    };
    assert_eq!(body.chats.len(), 1);
    let Some(chat::Kind::Chat(summary)) = body.chats[0].kind.as_ref() else {
        panic!("group summary required");
    };
    assert_eq!(
        (summary.id, summary.title.as_str(), summary.app_id),
        (created.group.id, "当前资料", Some(member.app_id))
    );
    assert_eq!(summary.creator, Some(false));
    assert_eq!((summary.date, summary.version), (1710000000, i32::MAX));
    let Some(chat_admin_rights::Kind::ChatAdminRights(rights)) = summary
        .admin_rights
        .as_ref()
        .and_then(|rights| rights.kind.as_ref())
    else {
        panic!("current administrator rights required");
    };
    assert_eq!(
        (rights.ban_users, rights.invite_users),
        (Some(true), Some(true))
    );
    assert_eq!(rights.add_admins, Some(false));
    let Some(chat_full::Kind::ChatFull(full)) = body.full_chat.unwrap().kind else {
        panic!("full group details required");
    };
    assert_eq!(full.about, "当前群简介");
    let Some(chat_participants::Kind::ChatParticipants(roster)) = full.participants.unwrap().kind
    else {
        panic!("current group roster required");
    };
    assert_eq!(roster.version, i32::MAX);
    assert_eq!(roster.participants.len(), 2);
    assert!(
        matches!(&roster.participants[0].kind, Some(chat_participant::Kind::ChatParticipantCreator(creator)) if creator.user_id==actor.user_id)
    );
    assert!(
        matches!(&roster.participants[1].kind, Some(chat_participant::Kind::ChatParticipantAdmin(admin)) if (admin.user_id,admin.inviter_id,admin.date)==(member.user_id,9007199254740995,1710000010))
    );
    assert_eq!(
        group_state_footprint(&mut observer),
        before,
        "queries do not mutate account state or receipts"
    );
}

/// Retains the existing trusted fixture binding while selecting a different current group member.
async fn bound_server_for_query(
    pool: PgPool,
    actor: AuthSessionScope,
) -> (MessageServer<InMemoryServerStorage>, AuthSessionScope) {
    let (server, actor, _, _) = bound_link(pool, actor, 0x79).await;
    (server, actor)
}

/// Rejects accidental network authentication in fixtures whose identity was already bound by the host.
struct AlreadyBoundAuthority;
impl im_protocol::server::session_auth::SessionAuthenticator for AlreadyBoundAuthority {
    /// The assembler test never asks a second verifier to replace the trusted fixture binding.
    fn verify_access_token<'a>(
        &'a self,
        _token: &'a str,
    ) -> im_protocol::server::session_auth::AuthFuture<
        'a,
        im_protocol::server::session_auth::AuthenticatedIdentity,
    > {
        Box::pin(async { panic!("identity is already bound by the fixture host") })
    }
}

/// An in-memory synchronized connection alone cannot authorize writes after its durable baseline disappears.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_require_the_persistent_group_sync_baseline_even_when_the_live_connection_gate_is_open(
) {
    // given
    let pool = restricted_pool();
    let (mut server, actor) = bound_server(pool.clone()).await;
    server
        .rpc_server_mut()
        .register_handler(create_chat_handler(
            pool,
            |_| Ok(()),
            |_| panic!("missing baseline must not publish"),
        ));
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            700,
            Vec::new()
        )
        .await
        .success
    );
    let mut conn = connection();
    let deleted = diesel::sql_query("DELETE FROM ab_im.im_sync_sessions WHERE app_id=$1 AND user_id=$2 AND device_id=$3 AND auth_session_id=$4::uuid")
        .bind::<BigInt,_>(actor.app_id).bind::<BigInt,_>(actor.user_id).bind::<BigInt,_>(actor.device_id)
        .bind::<Text,_>(actor.auth_session_id.to_string()).execute(&mut conn).unwrap();
    assert_eq!(deleted, 1);
    let before = group_state_footprint(&mut conn);
    // when
    let result = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        701,
        request(&actor).encode_to_vec(),
    )
    .await;
    // then
    expect_error(result, 428, "SYNC_BASELINE_REQUIRED");
    assert_eq!(group_state_footprint(&mut conn), before);
}

/// Repository failures expose bounded business reasons and never publish a partial mutation or SQL detail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_map_rejected_group_storage_without_leaking_private_database_diagnostics() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let pool = restricted_pool();
    let (mut server, actor) = bound_server(pool.clone()).await;
    let publications = Arc::new(AtomicUsize::new(0));
    let observed = publications.clone();
    server
        .rpc_server_mut()
        .register_handler(create_chat_handler(
            pool,
            |_| Ok(()),
            move |_| {
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        ));
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            600,
            Vec::new()
        )
        .await
        .success
    );
    let mut conn = connection();
    let before = group_state_footprint(&mut conn);
    let mut invalid_title = request(&actor);
    invalid_title.title = " \n ".into();
    let mut unavailable_member = request(&actor);
    let Some(input_user::Kind::InputUser(user)) = unavailable_member.users[0].kind.as_mut() else {
        panic!("concrete user required");
    };
    user.user_id = 9007199254740996;
    let mut excessive_members = request(&actor);
    excessive_members.users = (1..=201)
        .map(|id| InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id: id,
                app_id: Some(actor.app_id),
                ..Default::default()
            })),
        })
        .collect();
    // when / then
    for (index, (operation, code, reason)) in [
        (invalid_title, 400, "GROUP_TITLE_INVALID"),
        (unavailable_member, 404, "GROUP_MEMBER_NOT_AVAILABLE"),
        (excessive_members, 400, "GROUP_MEMBERS_INVALID"),
    ]
    .into_iter()
    .enumerate()
    {
        expect_error(
            invoke(
                &server,
                &actor,
                ApiMethodId::ApiMessagesCreatechat,
                601 + index as i64,
                operation.encode_to_vec(),
            )
            .await,
            code,
            reason,
        );
        assert_eq!(group_state_footprint(&mut conn), before);
        assert_eq!(publications.load(Ordering::SeqCst), 0);
    }
    let stable = request(&actor);
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesCreatechat,
            610,
            stable.encode_to_vec()
        )
        .await
        .success
    );
    let committed = group_state_footprint(&mut conn);
    let mut conflict = stable.clone();
    conflict.title.push_str(" changed");
    expect_error(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesCreatechat,
            611,
            conflict.encode_to_vec(),
        )
        .await,
        409,
        "GROUP_CREATE_REQUEST_CONFLICT",
    );
    assert_eq!(group_state_footprint(&mut conn), committed);
    assert_eq!(publications.load(Ordering::SeqCst), 2);
    conn.batch_execute("CREATE FUNCTION ab_im.group_rpc_fixture_private_failure() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture_private_sql_detail_7391'; END $$; CREATE TRIGGER group_rpc_fixture_private_failure BEFORE INSERT ON ab_im.group_create_requests FOR EACH ROW EXECUTE FUNCTION ab_im.group_rpc_fixture_private_failure();").unwrap();
    let failed = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        612,
        request(&actor).encode_to_vec(),
    )
    .await;
    conn.batch_execute("DROP TRIGGER group_rpc_fixture_private_failure ON ab_im.group_create_requests; DROP FUNCTION ab_im.group_rpc_fixture_private_failure();").unwrap();
    expect_error(failed, 503, "GROUP_CREATE_UNAVAILABLE");
    assert_eq!(group_state_footprint(&mut conn), committed);
    assert_eq!(publications.load(Ordering::SeqCst), 2);
}

/// A committed group reaches both local and remote synchronized Noise links through actual Redis.
#[cfg(feature = "redis-cache")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_deliver_committed_group_state_to_another_gateway_through_real_redis() {
    use im_protocol::protocol::{uk_update, uk_updates};
    use im_protocol::server::session_auth::Wire2SessionAuth;
    use im_protocol::wire2::{uk, ClientEvent};
    use mp_im::protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway};
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    // given
    let pool = restricted_pool();
    let (first, creator, mut local_frames, mut local_peer) =
        bound_link(pool.clone(), scope(), 0x77).await;
    let (second, recipient, mut remote_frames, mut remote_peer) = bound_link(
        pool.clone(),
        AuthSessionScope {
            user_id: 9007199254740994,
            protocol_session_id: 13,
            auth_session_id: Uuid::new_v4(),
            ..scope()
        },
        0x78,
    )
    .await;
    let url =
        std::env::var("MP_TEST_GROUP_REDIS_URL").expect("validated disposable loopback Redis URL");
    assert!(
        url.starts_with("redis://127.0.0.1:"),
        "loopback fixture Redis required"
    );
    let prefix = format!("mp:group-relay-{}:", Uuid::new_v4());
    let cache =
        CacheClient::open(&url, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
    let assemble = |server, node| {
        Wire2WebSocketGateway::new(
            server,
            Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
            tokio::runtime::Handle::current(),
            Wire2WebSocketConfig::default(),
        )
        .with_redis_envelope(
            pool.clone(),
            UpdatesConfig::default(),
            |_| Ok(()),
            cache.clone(),
            node,
        )
    };
    let (source, source_relay) = assemble(first, 71);
    let (target, target_relay) = assemble(second, 72);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !source_relay.is_subscribed() || !target_relay.is_subscribed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both real Redis subscriptions must be ready before creating the group");
    for (gateway, actor) in [(&source, &creator), (&target, &recipient)] {
        let server = gateway.message_server().read().await;
        assert!(
            invoke(
                &server,
                actor,
                ApiMethodId::ApiUpdatesGetstate,
                500,
                Vec::new()
            )
            .await
            .success
        );
    }
    // when
    let server = source.message_server().read().await;
    let response = invoke(
        &server,
        &creator,
        ApiMethodId::ApiMessagesCreatechat,
        501,
        request(&creator).encode_to_vec(),
    )
    .await;
    drop(server);
    // then
    assert!(response.success, "{response:?}");
    let Some(api_response::Result::Data(data)) = response.result else {
        panic!("group result required");
    };
    let group = MessagesCreateChatResponse::decode(data.as_slice())
        .unwrap()
        .conversation
        .unwrap();
    for (frames, peer) in [
        (&mut local_frames, &mut local_peer),
        (&mut remote_frames, &mut remote_peer),
    ] {
        let frame = tokio::time::timeout(Duration::from_secs(5), frames.recv())
            .await
            .expect("committed state must reach this node's sealed connection")
            .expect("fixture link remains open");
        let (ClientEvent::Messages(messages), _) = peer.on_frame(&frame).unwrap() else {
            panic!("sealed account state required");
        };
        assert_eq!(messages.len(), 1);
        let packet = uk::decode_push(&messages[0]).unwrap();
        let Some(uk_updates::Kind::Updates(packet)) = packet.kind else {
            panic!("account state packet required");
        };
        assert_eq!(
            packet.seq, 0,
            "state SEQ is not the outer message container position"
        );
        assert_eq!(packet.updates.len(), 1);
        let Some(uk_update::Kind::UpdateState(state)) = &packet.updates[0].kind else {
            panic!("state update required");
        };
        let entry = state.entry.as_ref().unwrap();
        assert_eq!(entry.entity_key, format!("chat:{}", group.id));
        assert!(entry.seq > 0);
        assert_eq!(entry.rev, 1);
        assert!(entry.data.as_ref().is_some_and(|data| !data.is_empty()));
    }
    drop((source_relay, target_relay));
}

/// The serving gateway assembler must register group creation and adapt state to its commit publisher.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_create_and_publish_group_state_through_the_serving_gateway_assembly() {
    use im_protocol::protocol::uk_update;
    use im_protocol::server::session_auth::Wire2SessionAuth;
    use mp_im::protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway};
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let published = Arc::new(Mutex::new(Vec::new()));
    let observed = published.clone();
    let quota = Arc::new(AtomicUsize::new(0));
    let checked = quota.clone();
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool,
        UpdatesConfig::default(),
        move |app| {
            assert_eq!(app, 901);
            checked.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        move |message| {
            observed.lock().unwrap().push(message.clone());
            Ok(())
        },
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            400,
            Vec::new()
        )
        .await
        .success
    );
    let operation = request(&actor);
    // when
    let first = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        401,
        operation.encode_to_vec(),
    )
    .await;
    // then
    assert!(
        first.success,
        "serving gateway must register the group controller: {first:?}"
    );
    let Some(api_response::Result::Data(data)) = first.result else {
        panic!("canonical group response required");
    };
    let first = MessagesCreateChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(first.replayed, Some(false));
    let reference = first.conversation.unwrap();
    assert_eq!(reference.kind, ConversationKind::Chat as i32);
    assert!(reference.id > 0);
    {
        let updates = published.lock().unwrap();
        assert_eq!(updates.len(), 2);
        for message in updates.iter() {
            assert_eq!(message.app_id, actor.app_id);
            assert!([actor.user_id, 9007199254740994].contains(&message.user_id));
            assert_eq!((message.pts, message.qts, message.seq), (0, 0, 0));
            assert_eq!((message.pts_count, message.qts_count), (0, 0));
            assert_eq!((message.account_seq, message.delivery_seq), (None, None));
            let Some(uk_update::Kind::UpdateState(state)) = message.update.kind.as_ref() else {
                panic!("state update required");
            };
            let entry = state.entry.as_ref().unwrap();
            assert_eq!(entry.entity_key, format!("chat:{}", reference.id));
            assert!(entry.seq > 0);
            assert_eq!(entry.rev, 1);
        }
    }
    let replay = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        402,
        operation.encode_to_vec(),
    )
    .await;
    assert!(replay.success, "{replay:?}");
    let Some(api_response::Result::Data(data)) = replay.result else {
        panic!("canonical replay required");
    };
    let replay = MessagesCreateChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(replay.conversation, Some(reference));
    assert_eq!(replay.replayed, Some(true));
    assert_eq!(published.lock().unwrap().len(), 2);
    assert_eq!(quota.load(Ordering::SeqCst), 2);
}

/// Failed best-effort online delivery cannot turn a committed group into a retryable creation error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_keep_the_committed_group_success_when_its_online_state_publisher_is_unavailable() {
    use mp_im::updates::types::UpdatesStorageError;
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let pool = restricted_pool();
    let (mut server, actor) = bound_server(pool.clone()).await;
    let publications = Arc::new(AtomicUsize::new(0));
    let attempted = publications.clone();
    server
        .rpc_server_mut()
        .register_handler(create_chat_handler(
            pool,
            |_| Ok(()),
            move |_| {
                attempted.fetch_add(1, Ordering::SeqCst);
                Err(UpdatesStorageError::Unavailable("fixture offline".into()))
            },
        ));
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            300,
            Vec::new()
        )
        .await
        .success
    );
    let operation = request(&actor);
    // when
    let first = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        301,
        operation.encode_to_vec(),
    )
    .await;
    // then
    assert!(first.success, "{first:?}");
    let Some(api_response::Result::Data(data)) = first.result else {
        panic!("committed group data required");
    };
    let first = MessagesCreateChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(first.replayed, Some(false));
    let reference = first.conversation.unwrap();
    assert_eq!(publications.load(Ordering::SeqCst), 2);
    let replay = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        302,
        operation.encode_to_vec(),
    )
    .await;
    assert!(replay.success, "{replay:?}");
    let Some(api_response::Result::Data(data)) = replay.result else {
        panic!("stable replay data required");
    };
    let replay = MessagesCreateChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(replay.conversation, Some(reference.clone()));
    assert_eq!(replay.replayed, Some(true));
    assert_eq!(publications.load(Ordering::SeqCst), 2);
    let mut conn = connection();
    let state_count = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.im_state_entries WHERE app_id=$1 AND entity_key=$2")
        .bind::<BigInt,_>(actor.app_id).bind::<Text,_>(format!("chat:{}", reference.id)).get_result::<Scalar>(&mut conn).unwrap().value;
    assert_eq!(
        state_count, 2,
        "both offline members retain their recoverable state"
    );
}

/// The new controller keeps legacy contexts at their original refusal and requires async dispatch.
#[tokio::test]
async fn should_preserve_the_legacy_creation_guard_without_touching_group_storage() {
    use im_protocol::server::rpc::RpcCancellationToken;
    use im_protocol::{ProtocolError, RpcContext};
    let pool = restricted_pool();
    let handler = create_chat_handler(
        pool,
        |_| panic!("legacy must not check mutation quota"),
        |_| panic!("legacy must not publish"),
    );
    let actor = scope();
    let context = RpcContext::builder()
        .connection_id("legacy-group".into())
        .session_id(actor.protocol_session_id)
        .device_id(actor.device_id)
        .user_id(Some(actor.user_id))
        .app_id(Some(actor.app_id))
        .auth_session_id(Some(actor.auth_session_id.to_string()))
        .tenant_id(Some(actor.tenant_id.to_string()))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesCreatechat as i32)
        .build();
    assert!(handler.supports_async_dispatch());
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesCreatechat as i32
    );
    assert_eq!(handler.timeout(), Duration::from_secs(5));
    assert!(matches!(
        handler.handle(&context, &[]),
        Err(ProtocolError::InternalError(_))
    ));
    let mut conn = connection();
    let before = group_state_footprint(&mut conn);
    let result = handler
        .handle_async(&context, &[0xff], RpcCancellationToken::default())
        .await;
    assert!(
        matches!(result,Err(ProtocolError::RpcError{code:501,message}) if message=="CHAT_CREATION_ATOMICITY_PENDING")
    );
    assert_eq!(group_state_footprint(&mut conn), before);
}

/// A deadline after COMMIT starts cannot erase the committed receipt or suppress its state notification.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_publish_a_group_committed_after_the_ack_deadline_and_replay_its_original_reference()
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    let pool = restricted_pool();
    let (mut server, actor) = bound_server(pool.clone()).await;
    let publications = Arc::new(AtomicUsize::new(0));
    let delivered = publications.clone();
    let finished = Arc::new(tokio::sync::Notify::new());
    let signal = finished.clone();
    server
        .rpc_server_mut()
        .register_handler(Box::new(Deadline(create_chat_handler(
            pool.clone(),
            |_| Ok(()),
            move |_| {
                if delivered.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
                    signal.notify_one();
                }
                Ok(())
            },
        ))));
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            200,
            Vec::new()
        )
        .await
        .success
    );
    let operation = request(&actor);
    let operation_id = operation.operation_id.clone().unwrap();
    let mut observer = connection();
    observer.batch_execute("CREATE FUNCTION ab_im.group_rpc_fixture_commit_pause() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(2); RETURN NEW; END $$;
        CREATE CONSTRAINT TRIGGER group_rpc_fixture_commit_pause AFTER INSERT ON ab_im.group_create_requests
        DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ab_im.group_rpc_fixture_commit_pause();").unwrap();
    let response = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        201,
        operation.encode_to_vec(),
    )
    .await;
    assert!(
        pool.try_get().is_none(),
        "the acknowledgement deadline must occur during the delayed final commit"
    );
    drop(pool.get_timeout(Duration::from_secs(4)).unwrap());
    observer.batch_execute("DROP TRIGGER group_rpc_fixture_commit_pause ON ab_im.group_create_requests; DROP FUNCTION ab_im.group_rpc_fixture_commit_pause();").unwrap();
    assert!(!response.success);
    let Some(api_response::Result::Error(error)) = response.result else {
        panic!("deadline response required");
    };
    assert_eq!(error.code, 408);
    tokio::time::timeout(Duration::from_secs(2), finished.notified())
        .await
        .expect("the committed worker must still publish both state entries");
    let group = diesel::sql_query(
        "SELECT group_id AS value FROM ab_im.group_create_requests WHERE operation_id=$1::uuid",
    )
    .bind::<Text, _>(operation_id)
    .get_result::<Scalar>(&mut observer)
    .unwrap()
    .value;
    let replay = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        202,
        operation.encode_to_vec(),
    )
    .await;
    assert!(replay.success, "{replay:?}");
    let Some(api_response::Result::Data(data)) = replay.result else {
        panic!("stable replay data required");
    };
    let replay = MessagesCreateChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(replay.conversation.unwrap().id, group);
    assert_eq!(replay.replayed, Some(true));
    assert_eq!(publications.load(Ordering::SeqCst), 2);
}

/// Applies a short host-controlled deadline while retaining the production handler and dispatcher.
struct Deadline(Box<dyn im_protocol::server::RpcHandler>);
impl im_protocol::server::RpcHandler for Deadline {
    /// Preserves the inner controller's explicit synchronous rejection.
    fn handle(
        &self,
        context: &im_protocol::RpcContext,
        params: &[u8],
    ) -> im_protocol::ProtocolResult<Vec<u8>> {
        self.0.handle(context, params)
    }
    /// Retains the selected production method.
    fn method_id(&self) -> i32 {
        self.0.method_id()
    }
    /// Selects a bounded deadline before the fixture's deliberately delayed SQL completes.
    fn timeout(&self) -> Duration {
        Duration::from_millis(500)
    }
    /// Leaves cooperative asynchronous dispatch enabled.
    fn supports_async_dispatch(&self) -> bool {
        self.0.supports_async_dispatch()
    }
    /// Forwards the actual server-issued cancellation token to the production controller.
    fn handle_async<'a>(
        &'a self,
        context: &'a im_protocol::RpcContext,
        params: &'a [u8],
        cancellation: im_protocol::server::rpc::RpcCancellationToken,
    ) -> im_protocol::server::rpc::RpcHandlerFuture<'a> {
        self.0.handle_async(context, params, cancellation)
    }
}

/// An explicit deadline during SQL must roll back before COMMIT and leave no committed publication.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_cancel_a_delayed_group_mutation_before_commit_when_the_server_deadline_expires() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let pool = restricted_pool();
    let (mut server, actor) = bound_server(pool.clone()).await;
    let publications = Arc::new(AtomicUsize::new(0));
    let delivered = publications.clone();
    server
        .rpc_server_mut()
        .register_handler(Box::new(Deadline(create_chat_handler(
            pool.clone(),
            |_| Ok(()),
            move |_| {
                delivered.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        ))));
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            100,
            Vec::new()
        )
        .await
        .success
    );
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    observer.batch_execute("CREATE FUNCTION ab_im.group_rpc_fixture_pause() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(2); RETURN NEW; END $$;
        CREATE TRIGGER group_rpc_fixture_pause BEFORE INSERT ON ab_im.group_create_requests FOR EACH ROW EXECUTE FUNCTION ab_im.group_rpc_fixture_pause();").unwrap();
    let response = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        101,
        request(&actor).encode_to_vec(),
    )
    .await;
    assert!(
        pool.try_get().is_none(),
        "the deadline must occur while the mutation still owns its connection"
    );
    drop(
        pool.get_timeout(Duration::from_secs(4))
            .expect("wait for the timed-out worker to finish"),
    );
    observer.batch_execute("DROP TRIGGER group_rpc_fixture_pause ON ab_im.group_create_requests; DROP FUNCTION ab_im.group_rpc_fixture_pause();").unwrap();
    assert!(!response.success);
    let Some(api_response::Result::Error(error)) = response.result else {
        panic!("deadline error required");
    };
    assert_eq!(error.code, 408);
    assert_eq!(error.message, "RPC_DEADLINE_EXCEEDED");
    assert_eq!(
        publications.load(Ordering::SeqCst),
        0,
        "a cancelled uncommitted operation must not publish"
    );
    assert_eq!(group_state_footprint(&mut observer), before);
}

/// Constructs one logical operation; callers clone it rather than generating another UUID for a retry.
fn request(actor: &AuthSessionScope) -> MessagesCreateChatRequest {
    MessagesCreateChatRequest {
        operation_id: Some(Uuid::new_v4().to_string()),
        title: "RPC 合同群".into(),
        ttl_period: None,
        users: vec![InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id: 9007199254740994,
                access_hash: 0,
                app_id: Some(actor.app_id),
            })),
        }],
    }
}

/// Requires the public code/reason and an empty private diagnostic body.
fn expect_error(response: ApiResponse, code: i32, reason: &str) {
    assert!(!response.success, "{response:?}");
    let Some(api_response::Result::Error(error)) = response.result else {
        panic!("RPC error required");
    };
    assert_eq!(error.code, code);
    assert_eq!(error.message, format!("RPC error: {code} - {reason}"));
    assert!(error.details.is_empty());
}

/// Admission rejects unready, unsupported and ambiguous selectors before quota or any group mutation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_reject_unsynchronized_or_invalid_group_payloads_before_quota_and_storage() {
    use im_protocol::protocol::{InputUserFromMessageCtor, InputUserSelfCtor};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let pool = restricted_pool();
    let (mut server, actor) = bound_server(pool.clone()).await;
    let quota = Arc::new(AtomicUsize::new(0));
    let counted = quota.clone();
    let published = Arc::new(AtomicUsize::new(0));
    let events = published.clone();
    server
        .rpc_server_mut()
        .register_handler(create_chat_handler(
            pool,
            move |_| {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            move |_| {
                events.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        ));
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    let valid = request(&actor);
    expect_error(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesCreatechat,
            10,
            valid.encode_to_vec(),
        )
        .await,
        428,
        "SYNC_BASELINE_REQUIRED",
    );
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            11,
            Vec::new()
        )
        .await
        .success
    );
    let mut cases = Vec::new();
    for operation in [
        None,
        Some("not-a-uuid".into()),
        Some(Uuid::nil().to_string()),
    ] {
        let mut bad = valid.clone();
        bad.operation_id = operation;
        cases.push((bad, 400, "GROUP_CREATE_OPERATION_INVALID"));
    }
    let mut bad = valid.clone();
    bad.ttl_period = Some(120);
    cases.push((bad, 501, "GROUP_TTL_NOT_IMPLEMENTED"));
    for users in [
        vec![],
        vec![InputUser { kind: None }],
        vec![InputUser {
            kind: Some(input_user::Kind::InputUserSelf(InputUserSelfCtor {})),
        }],
        vec![InputUser {
            kind: Some(input_user::Kind::InputUserFromMessage(
                InputUserFromMessageCtor {
                    peer: None,
                    msg_id: 1,
                    user_id: 9007199254740994,
                    app_id: Some(actor.app_id),
                },
            )),
        }],
        vec![InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id: 9007199254740994,
                access_hash: 0,
                app_id: Some(902),
            })),
        }],
        vec![InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id: 0,
                access_hash: 0,
                app_id: None,
            })),
        }],
    ] {
        let mut bad = valid.clone();
        bad.users = users;
        cases.push((bad, 400, "GROUP_MEMBERS_INVALID"));
    }
    for (index, (bad, code, reason)) in cases.into_iter().enumerate() {
        expect_error(
            invoke(
                &server,
                &actor,
                ApiMethodId::ApiMessagesCreatechat,
                20 + index as i64,
                bad.encode_to_vec(),
            )
            .await,
            code,
            reason,
        );
    }
    expect_error(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesCreatechat,
            50,
            vec![0xff],
        )
        .await,
        400,
        "GROUP_CREATE_INVALID",
    );
    assert_eq!(quota.load(Ordering::SeqCst), 0);
    assert_eq!(published.load(Ordering::SeqCst), 0);
    assert_eq!(group_state_footprint(&mut observer), before);
}

type PgPool = Pool<ConnectionManager<PgConnection>>;
const LINK: &str = "group-rpc-contract";

/// Ensures every pooled query executes under the actual non-owner IM application role.
#[derive(Debug)]
struct Restricted;
impl CustomizeConnection<PgConnection, diesel::r2d2::Error> for Restricted {
    /// Matches the gateway's serving role and schema path, leaving tenant GUCs transaction-local.
    fn on_acquire(&self, conn: &mut PgConnection) -> Result<(), diesel::r2d2::Error> {
        conn.batch_execute("SET ROLE ab_im_app; SET search_path TO ab_im,public")
            .map_err(diesel::r2d2::Error::QueryError)
    }
}

/// Reuses the fixture URL guard and a one-connection pool to detect publication before connection release.
fn restricted_pool() -> PgPool {
    drop(connection());
    Pool::builder()
        .max_size(1)
        .connection_timeout(Duration::from_secs(3))
        .connection_customizer(Box::new(Restricted))
        .build(ConnectionManager::new(
            std::env::var("MP_TEST_GROUP_DATABASE_URL").unwrap(),
        ))
        .unwrap()
}

/// Negotiates a real Noise capability and binds the fixture identity at the trusted host boundary.
async fn bound_server(pool: PgPool) -> (MessageServer<InMemoryServerStorage>, AuthSessionScope) {
    let (server, actor, _, _) = bound_link(pool, scope(), 0x76).await;
    (server, actor)
}

/// Keeps the authenticated peer endpoint and sealed outbound queue available for real relay assertions.
async fn bound_link(
    pool: PgPool,
    principal: AuthSessionScope,
    client_seed: u8,
) -> (
    MessageServer<InMemoryServerStorage>,
    AuthSessionScope,
    mpsc::UnboundedReceiver<Vec<u8>>,
    ClientEndpoint,
) {
    let mut server = MessageServer::with_key_manager(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
        ServerKeyManager::new(ServerKeySet::single_active([0x75; 32], now_us() - 1)),
    );
    Wire2Gateway::default()
        .install_envelope_policy(
            &[Wire2EnvelopeHost {
                app_ref: "group-rpc-fixture".into(),
                app_id: principal.app_id,
                tenant_id: principal.tenant_id,
            }],
            server.key_manager(),
        )
        .unwrap();
    let mut endpoint = server.key_manager().endpoint(TransportKind::Wss);
    let (mut client, init) = ClientEndpoint::connect(
        ClientHandshakeConfig {
            server_key: server.key_manager().pinned_key().unwrap(),
            app_ref: "group-rpc-fixture".into(),
            client_build: "native-group-contract".into(),
            transport: TransportKind::Wss,
            client_static_private: [client_seed; 32],
            offer: ClientOffer {
                capabilities: vec![MESSAGE_ENVELOPE_V2.into()],
                ..Default::default()
            },
            rekey: Default::default(),
        },
        ClientAuth::default(),
    )
    .unwrap();
    let (_, response) = endpoint.on_frame(&init, now_us()).unwrap();
    let (_, finish) = client.on_frame(&response[0]).unwrap();
    let (
        ServerEvent::Established {
            session, device_id, ..
        },
        _,
    ) = endpoint.on_frame(&finish[0], now_us()).unwrap()
    else {
        panic!("Noise establishment required");
    };
    let (outbound, inbound) = mpsc::unbounded_channel();
    server
        .register_device_connection(
            device_id,
            SealingConnection::new(
                WsOutboundConnection::new(LINK.into(), None, outbound),
                session,
            ),
        )
        .await
        .unwrap();
    let actor = AuthSessionScope {
        device_id,
        ..principal
    };
    server
        .bind_authenticated_connection(
            LINK,
            actor.device_id,
            actor.protocol_session_id,
            actor.user_id,
            actor.app_id,
            actor.auth_session_id.to_string(),
            actor.tenant_id.to_string(),
        )
        .unwrap();
    mp_im::envelope::sync::record_sync_authentication(&mut pool.get().unwrap(), &actor).unwrap();
    for handler in mp_im::envelope::rpc::sync_handlers(pool, UpdatesConfig::default()) {
        server.rpc_server_mut().register_handler(handler);
    }
    (server, actor, inbound, client)
}

/// Invokes the production dispatcher so request-controlled IDs cannot bypass its connection binding.
async fn invoke(
    server: &MessageServer<InMemoryServerStorage>,
    actor: &AuthSessionScope,
    method: ApiMethodId,
    id: i64,
    params: Vec<u8>,
) -> ApiResponse {
    server
        .dispatch_api_request(
            ApiRequest {
                request_id: id,
                app_id: actor.app_id,
                method_id: method as i32,
                params,
                ..Default::default()
            },
            actor.device_id,
            actor.protocol_session_id,
            LINK.into(),
        )
        .await
        .unwrap()
}

/// Exercises final commit visibility, released pooled connections and stable replay through the actual dispatcher.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_create_a_stable_group_through_verified_dispatch_and_publish_only_after_commit() {
    let pool = restricted_pool();
    let publish_pool = pool.clone();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let captured = observed.clone();
    let (mut server, actor) = bound_server(pool.clone()).await;
    server.rpc_server_mut().register_handler(create_chat_handler(pool,|_|Ok(()),move|update| {
        let _released=publish_pool.get_timeout(Duration::from_millis(500)).expect("release writer before publication");
        let mut conn=connection();conn.batch_execute("SET ROLE ab_im_app").unwrap();
        let group_id=update.entry.entity_key.strip_prefix("chat:").unwrap().parse::<i64>().unwrap();
        let count=mp_im::tenancy::run_for_tenant(&mut conn,scope().tenant_id,|tx| {
            diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.group_create_requests WHERE app_id=$1 AND group_id=$2")
                .bind::<BigInt,_>(update.app_id).bind::<BigInt,_>(group_id).get_result::<Scalar>(tx)
        }).unwrap().value;
        assert_eq!(count,1,"an independent restricted connection must observe the final group receipt");
        assert!(update.entry.seq>0);captured.lock().unwrap().push((update.app_id,update.user_id));Ok(())
    }));
    let baseline = invoke(
        &server,
        &actor,
        ApiMethodId::ApiUpdatesGetstate,
        1,
        Vec::new(),
    )
    .await;
    assert!(baseline.success, "{baseline:?}");
    let request = MessagesCreateChatRequest {
        operation_id: Some(Uuid::new_v4().to_string()),
        title: " 原生 RPC 三人群 ".into(),
        ttl_period: None,
        users: [9007199254740994, 9007199254740995]
            .into_iter()
            .map(|user_id| InputUser {
                kind: Some(input_user::Kind::InputUser(InputUserCtor {
                    user_id,
                    access_hash: 0,
                    app_id: Some(actor.app_id),
                })),
            })
            .collect(),
    };
    let first = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        2,
        request.encode_to_vec(),
    )
    .await;
    assert!(first.success, "{first:?}");
    let Some(api_response::Result::Data(data)) = first.result else {
        panic!("group response data required");
    };
    let first = MessagesCreateChatResponse::decode(data.as_slice()).unwrap();
    let reference = first
        .conversation
        .clone()
        .expect("canonical group reference");
    assert_eq!(
        (reference.kind, reference.user_lo, reference.user_hi),
        (ConversationKind::Chat as i32, 0, 0)
    );
    assert!(reference.id > 0);
    assert_eq!(first.replayed, Some(false));
    let replay = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesCreatechat,
        3,
        request.encode_to_vec(),
    )
    .await;
    assert!(replay.success, "{replay:?}");
    let Some(api_response::Result::Data(data)) = replay.result else {
        panic!("group replay data required");
    };
    let replay = MessagesCreateChatResponse::decode(data.as_slice()).unwrap();
    assert_eq!(replay.conversation, Some(reference));
    assert_eq!(replay.replayed, Some(true));
    assert_eq!(
        *observed.lock().unwrap(),
        vec![
            (901, 9007199254740993),
            (901, 9007199254740994),
            (901, 9007199254740995)
        ]
    );
}

/// The serving gateway publishes committed invitation state once and returns the original result on retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_publish_a_stable_group_invitation_through_the_serving_gateway_once() {
    use im_protocol::{
        protocol::{uk_update, MessagesAddChatUserRequest, MessagesAddChatUserResponse},
        server::session_auth::Wire2SessionAuth,
    };
    use mp_im::{
        groups::create_group_with_state,
        protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let group = create_group_with_state(
        &mut pool.get().unwrap(),
        &actor,
        "邀请网关合同",
        &[9007199254740994],
    )
    .unwrap();
    let id = group.group.id;
    let published = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&published);
    let quota = Arc::new(AtomicUsize::new(0));
    let checked = Arc::clone(&quota);
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool,
        UpdatesConfig::default(),
        move |app| {
            assert_eq!(app, 901);
            checked.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        move |message| {
            let mut observer = connection();
            let committed = diesel::sql_query(
                "SELECT member_revision AS value FROM ab_im.chats WHERE app_id=$1 AND id=$2",
            )
            .bind::<BigInt, _>(message.app_id)
            .bind::<BigInt, _>(id)
            .get_result::<Scalar>(&mut observer)
            .unwrap()
            .value;
            assert_eq!(committed, 2, "publisher must see the committed roster");
            observed.lock().unwrap().push(message.clone());
            Ok(())
        },
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            2100,
            Vec::new()
        )
        .await
        .success
    );
    let request = MessagesAddChatUserRequest {
        chat_id: id,
        user_id: Some(InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id: 9007199254740995,
                access_hash: 0,
                app_id: Some(actor.app_id),
            })),
        }),
        fwd_limit: 0,
        operation_id: Some(Uuid::new_v4().to_string()),
    };

    // when / then
    for (replayed, request_id) in [(false, 2101), (true, 2102)] {
        let response = invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesAddchatuser,
            request_id,
            request.encode_to_vec(),
        )
        .await;
        assert!(
            response.success,
            "serving gateway must route invitation: {response:?}"
        );
        let Some(api_response::Result::Data(bytes)) = response.result else {
            panic!("invitation data required");
        };
        let receipt = MessagesAddChatUserResponse::decode(bytes.as_slice()).unwrap();
        assert_eq!(receipt.replayed, Some(replayed));
        assert_eq!(receipt.changed, Some(true));
        assert_eq!(receipt.member_revision, Some(2));
        let reference = receipt.conversation.unwrap();
        assert_eq!(
            (
                reference.kind,
                reference.id,
                reference.user_lo,
                reference.user_hi
            ),
            (ConversationKind::Chat as i32, id, 0, 0)
        );
        let notifications = published.lock().unwrap();
        assert_eq!(
            notifications
                .iter()
                .map(|message| message.user_id)
                .collect::<Vec<_>>(),
            [actor.user_id, 9007199254740994, 9007199254740995]
        );
        for message in notifications.iter() {
            let Some(uk_update::Kind::UpdateState(state)) = &message.update.kind else {
                panic!("expected account state");
            };
            assert_eq!(
                state.entry.as_ref().unwrap().entity_key,
                format!("chat:{id}")
            );
        }
    }
    assert_eq!(quota.load(Ordering::SeqCst), 2);
}

/// Invalid or unsynchronized invitations must never enter the mutation quota or PostgreSQL.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_refuse_unsynchronized_and_invalid_group_invitations_before_quota() {
    use im_protocol::protocol::MessagesAddChatUserRequest;
    use mp_im::{
        groups::create_group_with_state, protocol::group_invite::invite_chat_user_handler,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let pool = restricted_pool();
    let (mut server, actor) = bound_server(pool.clone()).await;
    let group = create_group_with_state(
        &mut pool.get().unwrap(),
        &actor,
        "邀请门禁",
        &[9007199254740994],
    )
    .unwrap();
    let quota = Arc::new(AtomicUsize::new(0));
    let checked = Arc::clone(&quota);
    server
        .rpc_server_mut()
        .register_handler(invite_chat_user_handler(
            pool,
            move |_| {
                checked.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |_| panic!("invalid request must not publish"),
        ));
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    let method = ApiMethodId::ApiMessagesAddchatuser;
    let valid_user = InputUser {
        kind: Some(input_user::Kind::InputUser(InputUserCtor {
            user_id: 9007199254740995,
            access_hash: 0,
            app_id: Some(actor.app_id),
        })),
    };
    let valid = MessagesAddChatUserRequest {
        chat_id: group.group.id,
        user_id: Some(valid_user),
        fwd_limit: 0,
        operation_id: Some(Uuid::new_v4().to_string()),
    };

    // when / then
    expect_error(
        invoke(&server, &actor, method, 2200, valid.encode_to_vec()).await,
        428,
        "SYNC_BASELINE_REQUIRED",
    );
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            2201,
            Vec::new()
        )
        .await
        .success
    );
    let mut foreign = valid.clone();
    let Some(input_user::Kind::InputUser(user)) = foreign.user_id.as_mut().unwrap().kind.as_mut()
    else {
        unreachable!()
    };
    user.app_id = Some(actor.app_id + 1);
    for (offset, (bytes, reason)) in [
        (vec![0xff], "GROUP_INVITE_INVALID"),
        (
            MessagesAddChatUserRequest {
                operation_id: None,
                ..valid.clone()
            }
            .encode_to_vec(),
            "GROUP_MEMBER_OPERATION_INVALID",
        ),
        (
            MessagesAddChatUserRequest {
                operation_id: Some(Uuid::nil().to_string()),
                ..valid.clone()
            }
            .encode_to_vec(),
            "GROUP_MEMBER_OPERATION_INVALID",
        ),
        (
            MessagesAddChatUserRequest {
                fwd_limit: 1,
                ..valid.clone()
            }
            .encode_to_vec(),
            "GROUP_INVITE_INVALID",
        ),
        (
            MessagesAddChatUserRequest {
                chat_id: 0,
                ..valid
            }
            .encode_to_vec(),
            "GROUP_INVITE_INVALID",
        ),
        (foreign.encode_to_vec(), "GROUP_INVITE_INVALID"),
    ]
    .into_iter()
    .enumerate()
    {
        expect_error(
            invoke(&server, &actor, method, 2202 + offset as i64, bytes).await,
            400,
            reason,
        );
    }
    assert_eq!(quota.load(Ordering::SeqCst), 0);
    assert_eq!(group_state_footprint(&mut observer), before);
}

/// Sends once to committed members, replays the original receipt, and removes future delivery to a former member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_send_group_messages_once_and_publish_only_to_current_members() {
    use im_protocol::{
        protocol::{
            message_content, message_envelope, uk_update, ConversationRef, MessageContent,
            MessageEnvelope, MessagesSendRequest, MessagesSendResponse, TextContent,
        },
        server::session_auth::Wire2SessionAuth,
    };
    use mp_im::{
        envelope::sync::{read_account_pts, AccountPtsDifference},
        groups::{create_group_with_state, remove_group_member},
        protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
    };

    let pool = restricted_pool();
    let (server, owner) = bound_server(pool.clone()).await;
    let bob = 9007199254740994;
    let carol = 9007199254740995;
    let carol_scope = AuthSessionScope {
        user_id: carol,
        ..owner.clone()
    };
    let carol_difference = |from| {
        read_account_pts(
            &mut pool.get().unwrap(),
            &carol_scope,
            from,
            Some(10),
            &UpdatesConfig::default(),
        )
        .unwrap()
    };
    let AccountPtsDifference::Page {
        head_pts: carol_start,
        ..
    } = carol_difference(0)
    else {
        panic!("expected initialized recipient difference");
    };
    let group = create_group_with_state(
        &mut pool.get().unwrap(),
        &owner,
        "群消息发送",
        &[bob, carol],
    )
    .unwrap()
    .group
    .id;
    let group_initial_pts = 9007199254740993_i64;
    let mut observer = connection();
    diesel::sql_query("UPDATE ab_im.chats SET pts=$3 WHERE app_id=$1 AND id=$2")
        .bind::<BigInt, _>(owner.app_id)
        .bind::<BigInt, _>(group)
        .bind::<BigInt, _>(group_initial_pts)
        .execute(&mut observer)
        .unwrap();
    let published = Arc::new(Mutex::new(Vec::new()));
    let events = published.clone();
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool.clone(),
        UpdatesConfig::default(),
        |_| Ok(()),
        move |event| {
            let Some(uk_update::Kind::UpdateMessage(update)) = &event.update.kind else {
                panic!("expected a canonical message update");
            };
            let message = update.message.as_ref().unwrap();
            let sequence = message.key.as_ref().unwrap().conv_seq;
            let committed_pts = diesel::sql_query(
                "SELECT group_pts AS value FROM ab_im.im_messages
             WHERE app_id=$1 AND conversation_id=$2 AND conv_seq=$3",
            )
            .bind::<BigInt, _>(event.app_id)
            .bind::<Text, _>(format!("chat:{group}"))
            .bind::<BigInt, _>(sequence)
            .get_result::<Scalar>(&mut connection())
            .unwrap()
            .value;
            assert_eq!(committed_pts, group_initial_pts + sequence);
            events
                .lock()
                .unwrap()
                .push((sequence, event.user_id, message.out, update.pts));
            Ok(())
        },
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &owner,
            ApiMethodId::ApiUpdatesGetstate,
            2600,
            Vec::new()
        )
        .await
        .success
    );
    let request = |random_id, text: &str| MessagesSendRequest {
        envelopes: vec![MessageEnvelope {
            version: 1,
            random_id,
            conversation: Some(ConversationRef {
                kind: ConversationKind::Chat as i32,
                id: group,
                ..Default::default()
            }),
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
    let mut first = None;
    for (request_id, random_id, duplicate, sequence) in [
        (2601, 771, false, 1),
        (2602, 771, true, 1),
        (2603, 772, false, 2),
    ] {
        if request_id == 2603 {
            let AccountPtsDifference::Page {
                updates,
                covered_pts,
                ..
            } = carol_difference(carol_start)
            else {
                panic!("current group member must recover the message from account PTS");
            };
            assert_eq!(covered_pts, carol_start + 1);
            assert!(matches!(
                updates[0].kind,
                Some(uk_update::Kind::UpdateMessage(_))
            ));
            remove_group_member(&mut pool.get().unwrap(), &owner, group, carol).unwrap();
        }
        let response = invoke(
            &server,
            &owner,
            ApiMethodId::ApiMessagesSend,
            request_id,
            request(random_id, "独立网关群消息").encode_to_vec(),
        )
        .await;
        assert!(
            response.success,
            "expected canonical group send: {response:?}"
        );
        let Some(api_response::Result::Data(bytes)) = response.result else {
            panic!("group send receipt required");
        };
        let mut response = MessagesSendResponse::decode(bytes.as_slice()).unwrap();
        assert_eq!(response.results.len(), 1);
        let mut receipt = response.results.remove(0);
        assert_eq!(receipt.key.as_ref().unwrap().conv_seq, sequence);
        assert_eq!(receipt.duplicate, duplicate);
        if duplicate {
            receipt.duplicate = false;
            assert_eq!(Some(&receipt), first.as_ref());
            assert_eq!(published.lock().unwrap().len(), 3);
        } else if sequence == 1 {
            first = Some(receipt);
        }
    }
    assert_eq!(
        carol_difference(carol_start),
        AccountPtsDifference::TooLong {
            head_pts: carol_start + 1
        },
        "a removed member must rebuild its cursor without receiving retained group payloads"
    );
    let published = published.lock().unwrap();
    assert_eq!(
        published
            .iter()
            .map(|&(sequence, user, out, _)| (sequence, user, out))
            .collect::<Vec<_>>(),
        [
            (1, owner.user_id, true),
            (1, bob, false),
            (1, carol, false),
            (2, owner.user_id, true),
            (2, bob, false)
        ]
    );
    drop(published);
    let former_scope = AuthSessionScope {
        auth_session_id: Uuid::new_v4(),
        ..carol_scope
    };
    let (former_server, former) = bound_server_for_query(pool.clone(), former_scope).await;
    let former_gateway = Wire2WebSocketGateway::new(
        former_server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool,
        UpdatesConfig::default(),
        |_| Ok(()),
        |_| panic!("a removed caller cannot publish messages"),
    );
    let server = former_gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &former,
            ApiMethodId::ApiUpdatesGetstate,
            2604,
            Vec::new()
        )
        .await
        .success
    );
    expect_error(
        invoke(
            &server,
            &former,
            ApiMethodId::ApiMessagesSend,
            2605,
            request(773, "已经离群").encode_to_vec(),
        )
        .await,
        404,
        "GROUP_NOT_AVAILABLE",
    );
}

/// Routes a canonical basic-group history request through serving authorization and page projection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_dispatch_group_history_with_the_exact_visible_head_and_reject_an_unavailable_group()
{
    use diesel::sql_types::{Binary, Uuid as SqlUuid};
    use im_protocol::{
        protocol::{
            message_content, message_envelope, ConversationRef, MessageContent, MessageEnvelope,
            MessagesGetHistoryRequest, MessagesGetHistoryResponse, TextContent,
        },
        server::session_auth::Wire2SessionAuth,
    };
    use mp_im::{
        groups::create_group_with_state,
        protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
    };

    let pool = restricted_pool();
    let (server, owner) = bound_server(pool.clone()).await;
    let group = create_group_with_state(
        &mut pool.get().unwrap(),
        &owner,
        "群消息历史",
        &[9007199254740994],
    )
    .unwrap()
    .group
    .id;
    let sequence = 9007199254740998_i64;
    let reference = ConversationRef {
        kind: ConversationKind::Chat as i32,
        id: group,
        ..Default::default()
    };
    let key = format!("chat:{group}");
    let mut observer = connection();
    diesel::sql_query(
        "INSERT INTO ab_im.im_conversations
            (tenant_id,app_id,conversation_id,kind,chat_id,user_lo,user_hi,next_conv_seq,top_conv_seq)
         VALUES ($1,$2,$3,2,$4,0,0,$5::bigint+1,$5)",
    )
    .bind::<SqlUuid,_>(owner.tenant_id).bind::<BigInt,_>(owner.app_id)
    .bind::<Text,_>(&key).bind::<BigInt,_>(group).bind::<BigInt,_>(sequence)
    .execute(&mut observer).unwrap();
    let envelope = MessageEnvelope {
        version: 1,
        conversation: Some(reference.clone()),
        sender_user_id: owner.user_id,
        random_id: 739,
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: "群消息".into(),
                ..Default::default()
            })),
            ..Default::default()
        })),
        ..Default::default()
    };
    diesel::sql_query(
        "INSERT INTO ab_im.im_messages
            (tenant_id,app_id,conversation_id,conv_seq,sender_user_id,random_id,date,envelope,group_pts)
         VALUES ($1,$2,$3,$4,$5,739,now(),$6,3)",
    )
    .bind::<SqlUuid,_>(owner.tenant_id).bind::<BigInt,_>(owner.app_id)
    .bind::<Text,_>(&key).bind::<BigInt,_>(sequence).bind::<BigInt,_>(owner.user_id)
    .bind::<Binary,_>(envelope.encode_to_vec()).execute(&mut observer).unwrap();
    diesel::sql_query("UPDATE ab_im.chats SET pts=3 WHERE app_id=$1 AND id=$2")
        .bind::<BigInt, _>(owner.app_id)
        .bind::<BigInt, _>(group)
        .execute(&mut observer)
        .unwrap();
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(pool, UpdatesConfig::default(), |_| Ok(()), |_| Ok(()));
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &owner,
            ApiMethodId::ApiUpdatesGetstate,
            2500,
            Vec::new()
        )
        .await
        .success
    );

    let method = ApiMethodId::ApiMessagesGethistory;
    let request = MessagesGetHistoryRequest {
        conversation: Some(reference.clone()),
        limit: 20,
        ..Default::default()
    };
    let packet = invoke(&server, &owner, method, 2501, request.encode_to_vec()).await;
    assert!(
        packet.success,
        "group history must be served, got {packet:?}"
    );
    let Some(api_response::Result::Data(bytes)) = packet.result else {
        panic!("expected canonical group history");
    };
    let page = MessagesGetHistoryResponse::decode(bytes.as_slice()).unwrap();
    assert_eq!(page.top_conv_seq, sequence);
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].key.as_ref().unwrap().conv_seq, sequence);
    assert!(page.messages[0].out);
    assert_eq!(page.messages[0].envelope.as_ref(), Some(&envelope));

    let absent = MessagesGetHistoryRequest {
        conversation: Some(ConversationRef {
            id: i64::MAX,
            ..reference
        }),
        ..request
    };
    expect_error(
        invoke(&server, &owner, method, 2502, absent.encode_to_vec()).await,
        404,
        "GROUP_HISTORY_NOT_AVAILABLE",
    );
}

/// Discovers empty current groups through the opt-in Wire2 snapshot without changing legacy pages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_page_existing_basic_groups_only_for_current_members_and_opted_in_clients() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use im_protocol::{
        protocol::{MessagesGetDialogsRequest, MessagesGetDialogsResponse},
        server::session_auth::Wire2SessionAuth,
    };
    use mp_im::{
        envelope::dialogs::read_dialog_page,
        groups::{create_group_with_state, remove_group_member},
        protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
    };

    let pool = restricted_pool();
    let (server, owner) = bound_server(pool.clone()).await;
    let mut bob = owner.clone();
    bob.user_id = 9007199254740994;
    let carol = 9007199254740995;
    let make_group = |title, scope: &AuthSessionScope, member| {
        create_group_with_state(&mut pool.get().unwrap(), scope, title, &[member])
            .unwrap()
            .group
            .id
    };
    let first = make_group("新设备群 A", &owner, bob.user_id);
    let second = make_group("新设备群 B", &owner, bob.user_id);
    let hidden = make_group("只向其他成员展示", &bob, carol);
    diesel::sql_query(
        "UPDATE ab_im.chats SET created_at = to_timestamp(2000000000)
                       WHERE app_id = $1 AND id IN ($2, $3, $4)",
    )
    .bind::<BigInt, _>(owner.app_id)
    .bind::<BigInt, _>(first)
    .bind::<BigInt, _>(second)
    .bind::<BigInt, _>(hidden)
    .execute(&mut connection())
    .unwrap();
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool.clone(),
        UpdatesConfig::default(),
        |_| Ok(()),
        |_| Ok(()),
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &owner,
            ApiMethodId::ApiUpdatesGetstate,
            6810,
            Vec::new()
        )
        .await
        .success
    );
    let method = ApiMethodId::ApiMessagesGetdialogs;
    let read = async |query: MessagesGetDialogsRequest, id| {
        let reply = invoke(&server, &owner, method, id, query.encode_to_vec()).await;
        assert!(reply.success, "{reply:?}");
        let Some(api_response::Result::Data(bytes)) = reply.result else {
            panic!("missing dialog snapshot");
        };
        MessagesGetDialogsResponse::decode(bytes.as_slice()).unwrap()
    };
    let request = MessagesGetDialogsRequest {
        limit: 1,
        include_basic_groups: true,
        ..Default::default()
    };
    let legacy = read(
        MessagesGetDialogsRequest {
            include_basic_groups: false,
            ..request.clone()
        },
        6811,
    )
    .await;
    assert!(legacy
        .items
        .iter()
        .all(|item| item.conversation.as_ref().unwrap().kind == ConversationKind::Dm as i32));
    let a = read(request.clone(), 6812).await;
    assert!(a.has_more && !a.next_cursor.is_empty());
    let b = read(
        MessagesGetDialogsRequest {
            cursor: a.next_cursor.clone(),
            ..request.clone()
        },
        6813,
    )
    .await;
    let mut expected = [first, second];
    expected.sort_by_key(|id| std::cmp::Reverse(format!("chat:{id}")));
    for (page, id) in [(&a, expected[0]), (&b, expected[1])] {
        let [item] = page.items.as_slice() else {
            panic!("expected one group dialog")
        };
        let group = item.conversation.as_ref().unwrap();
        assert_eq!((group.kind, group.id), (ConversationKind::Chat as i32, id));
        assert_eq!(item.top_conv_seq, 0);
        assert!(item.top_message.is_none());
        assert_eq!(item.top_date_ms, 2_000_000_000_000);
    }
    let wrong_scope_cursor = URL_SAFE_NO_PAD.encode(format!(
        "2000000000000:chat:{first}:{}:{}",
        owner.app_id, bob.user_id
    ));
    expect_error(
        invoke(
            &server,
            &owner,
            method,
            6814,
            MessagesGetDialogsRequest {
                cursor: wrong_scope_cursor,
                ..request.clone()
            }
            .encode_to_vec(),
        )
        .await,
        400,
        "LIMIT_INVALID",
    );

    remove_group_member(&mut pool.get().unwrap(), &owner, first, bob.user_id).unwrap();
    let bob_page = read_dialog_page(
        &mut pool.get().unwrap(),
        &bob,
        &MessagesGetDialogsRequest {
            limit: 100,
            ..request
        },
    )
    .unwrap();
    let groups: Vec<_> = bob_page
        .items
        .iter()
        .filter_map(|item| item.conversation.as_ref())
        .filter(|group| group.kind == ConversationKind::Chat as i32)
        .map(|group| group.id)
        .collect();
    assert!(!groups.contains(&first));
    assert!(groups.contains(&second) && groups.contains(&hidden));
}

/// Publishes the committed administrator roster once and returns the original receipt on replay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_dispatch_and_publish_a_stable_admin_change_through_the_serving_gateway() {
    use im_protocol::{
        protocol::{uk_update, MessagesEditChatAdminRequest, MessagesEditChatAdminResponse},
        server::session_auth::Wire2SessionAuth,
    };
    use mp_im::{
        groups::{create_group_with_state, read_group},
        protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
    };

    let bob = 9007199254740994;
    let carol = 9007199254740995;
    let pool = restricted_pool();
    let (server, owner) = bound_server(pool.clone()).await;
    let id = create_group_with_state(
        &mut pool.get().unwrap(),
        &owner,
        "管理员网关合同",
        &[bob, carol],
    )
    .unwrap()
    .group
    .id;
    let published = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&published);
    let verified_owner = owner.clone();
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool,
        UpdatesConfig::default(),
        |app| {
            assert_eq!(app, 901);
            Ok(())
        },
        move |message| {
            let roster = read_group(&mut connection(), &verified_owner, id).unwrap();
            assert_eq!(roster.member_revision, 2);
            assert!(roster
                .members
                .iter()
                .any(|member| member.user_id == bob && member.role == "admin"));
            let Some(uk_update::Kind::UpdateState(state)) = &message.update.kind else {
                panic!("expected committed role state");
            };
            let entry = state.entry.as_ref().unwrap();
            assert_eq!(
                (entry.entity_key.as_str(), entry.rev, entry.removed),
                (format!("chat:{id}").as_str(), 2, false)
            );
            observed.lock().unwrap().push(message.user_id);
            Ok(())
        },
    );
    let server = gateway.message_server().read().await;
    let method = ApiMethodId::ApiMessagesEditchatadmin;
    let request = MessagesEditChatAdminRequest {
        chat_id: id,
        is_admin: true,
        user_id: Some(InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id: bob,
                access_hash: 0,
                app_id: Some(owner.app_id),
            })),
        }),
        operation_id: Some(Uuid::new_v4().to_string()),
    };
    expect_error(
        invoke(&server, &owner, method, 2400, request.encode_to_vec()).await,
        428,
        "SYNC_BASELINE_REQUIRED",
    );
    assert!(
        invoke(
            &server,
            &owner,
            ApiMethodId::ApiUpdatesGetstate,
            2401,
            Vec::new()
        )
        .await
        .success
    );
    let missing_key = MessagesEditChatAdminRequest {
        operation_id: None,
        ..request.clone()
    };
    expect_error(
        invoke(&server, &owner, method, 2402, missing_key.encode_to_vec()).await,
        400,
        "GROUP_MEMBER_OPERATION_INVALID",
    );
    for (request_id, replayed) in [(2403, false), (2404, true)] {
        let response = invoke(&server, &owner, method, request_id, request.encode_to_vec()).await;
        assert!(
            response.success,
            "expected serving admin receipt: {response:?}"
        );
        let Some(api_response::Result::Data(bytes)) = response.result else {
            panic!("admin receipt data required");
        };
        let receipt = MessagesEditChatAdminResponse::decode(bytes.as_slice()).unwrap();
        assert!(receipt.result);
        assert_eq!(
            (receipt.replayed, receipt.changed, receipt.member_revision),
            (Some(replayed), Some(true), Some(2))
        );
        let reference = receipt.conversation.unwrap();
        assert_eq!(
            (reference.kind, reference.id),
            (ConversationKind::Chat as i32, id)
        );
        assert_eq!(
            published.lock().unwrap().as_slice(),
            &[owner.user_id, bob, carol]
        );
    }
    let conflicting = MessagesEditChatAdminRequest {
        is_admin: false,
        ..request
    };
    expect_error(
        invoke(&server, &owner, method, 2405, conflicting.encode_to_vec()).await,
        409,
        "GROUP_MEMBER_REQUEST_CONFLICT",
    );
}

/// Serves a scoped removal, publishes the committed tombstone and replays without publishing again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_dispatch_and_publish_a_stable_group_removal_through_the_serving_gateway() {
    use im_protocol::{
        protocol::{uk_update, MessagesDeleteChatUserRequest, MessagesDeleteChatUserResponse},
        server::session_auth::Wire2SessionAuth,
    };
    use mp_im::{
        groups::{create_group_with_state, read_group},
        protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    // given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let target = 9007199254740995;
    let id = create_group_with_state(
        &mut pool.get().unwrap(),
        &actor,
        "移除网关合同",
        &[9007199254740994, target],
    )
    .unwrap()
    .group
    .id;
    let published = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&published);
    let quota = Arc::new(AtomicUsize::new(0));
    let checked = Arc::clone(&quota);
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool,
        UpdatesConfig::default(),
        move |app| {
            assert_eq!(app, 901);
            checked.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        move |message| {
            let revision = diesel::sql_query(
                "SELECT member_revision AS value FROM ab_im.chats WHERE app_id=$1 AND id=$2",
            )
            .bind::<BigInt, _>(message.app_id)
            .bind::<BigInt, _>(id)
            .get_result::<Scalar>(&mut connection())
            .unwrap();
            assert_eq!(revision.value, 2, "publisher must see committed removal");
            observed.lock().unwrap().push(message.clone());
            Ok(())
        },
    );
    let server = gateway.message_server().read().await;
    let method = ApiMethodId::ApiMessagesDeletechatuser;
    let request = MessagesDeleteChatUserRequest {
        revoke_history: Some(false),
        chat_id: id,
        user_id: Some(InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id: target,
                access_hash: 0,
                app_id: Some(actor.app_id),
            })),
        }),
        operation_id: Some(Uuid::new_v4().to_string()),
    };

    // when / then: request validation precedes quota and mutation.
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    expect_error(
        invoke(&server, &actor, method, 2300, request.encode_to_vec()).await,
        428,
        "SYNC_BASELINE_REQUIRED",
    );
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            2301,
            Vec::new()
        )
        .await
        .success
    );
    for (request_id, invalid, reason) in [
        (
            2302,
            MessagesDeleteChatUserRequest {
                revoke_history: Some(true),
                ..request.clone()
            },
            "GROUP_REMOVE_INVALID",
        ),
        (
            2303,
            MessagesDeleteChatUserRequest {
                operation_id: None,
                ..request.clone()
            },
            "GROUP_MEMBER_OPERATION_INVALID",
        ),
        (
            2304,
            MessagesDeleteChatUserRequest {
                chat_id: 0,
                ..request.clone()
            },
            "GROUP_REMOVE_INVALID",
        ),
    ] {
        expect_error(
            invoke(&server, &actor, method, request_id, invalid.encode_to_vec()).await,
            400,
            reason,
        );
    }
    assert_eq!(quota.load(Ordering::SeqCst), 0);
    assert_eq!(group_state_footprint(&mut observer), before);

    for (request_id, replayed) in [(2305, false), (2306, true)] {
        let response = invoke(&server, &actor, method, request_id, request.encode_to_vec()).await;
        assert!(
            response.success,
            "expected serving removal receipt: {response:?}"
        );
        let Some(api_response::Result::Data(bytes)) = response.result else {
            panic!("removal data required");
        };
        let receipt = MessagesDeleteChatUserResponse::decode(bytes.as_slice()).unwrap();
        assert_eq!(receipt.replayed, Some(replayed));
        assert_eq!(receipt.changed, Some(true));
        assert_eq!(receipt.member_revision, Some(2));
        let reference = receipt.conversation.unwrap();
        assert_eq!(
            (
                reference.kind,
                reference.id,
                reference.user_lo,
                reference.user_hi
            ),
            (ConversationKind::Chat as i32, id, 0, 0)
        );
        let notifications = published.lock().unwrap();
        assert_eq!(
            notifications
                .iter()
                .map(|message| message.user_id)
                .collect::<Vec<_>>(),
            [actor.user_id, 9007199254740994, target]
        );
        for message in notifications.iter() {
            let Some(uk_update::Kind::UpdateState(state)) = &message.update.kind else {
                panic!("expected account state");
            };
            let entry = state.entry.as_ref().unwrap();
            assert_eq!(entry.entity_key, format!("chat:{id}"));
            assert_eq!(entry.removed, message.user_id == target);
            assert_eq!(entry.data.is_none(), message.user_id == target);
        }
    }
    assert_eq!(quota.load(Ordering::SeqCst), 2);
    let former_member = AuthSessionScope {
        user_id: target,
        ..actor
    };
    assert!(matches!(
        read_group(&mut observer, &former_member, id),
        Err(mp_im::groups::GroupStorageError::Validation(reason)) if reason == "GROUP_NOT_AVAILABLE"
    ));
}
