//! PostgreSQL contract for deterministic platform device IDs in the existing IM registry.

use std::sync::Barrier;

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};
use diesel::{Connection, OptionalExtension, PgConnection, QueryableByName, RunQueryDsl};
use mp_server::messaging::protocol_id_allocator::ProtocolIdAllocator;
use mp_server::messaging::protocol_storage::register_platform_device_id;
use mp_server::repository::diesel_impl::TenantTx;
use mp_server::repository::RepositoryError;
use uuid::Uuid;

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
        protocol::{user, users_user_full, ApiMethodId, UsersGetFullUserResponse},
        server::rpc::RpcHandler,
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
