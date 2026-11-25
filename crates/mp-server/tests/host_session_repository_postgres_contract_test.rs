//! PostgreSQL contract for host session issuance.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Barrier;

use chrono::{Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Binary, Bool, Text, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use mp_server::repository::diesel_impl::{
    device_key::DeviceScope,
    host_session::{HostSessionError, HostSessionRepository, HostSessionRequest, HostUserProfile},
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

#[derive(QueryableByName)]
struct UserRef {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Text)]
    user_ref: String,
}

/// Creates two webhook clients whose consent scopes differ for the same user.
fn seed_profile_subscriptions(conn: &mut PgConnection, tenant: Uuid, user: Uuid) {
    let org = Uuid::now_v7();
    let profile_app = Uuid::now_v7();
    let other_app = Uuid::now_v7();
    conn.batch_execute(&format!(
        "INSERT INTO public.users(id,tenant_id,username,email,password_hash)
           VALUES (100103,'{tenant}','owner','owner@example.test','fixture');
         INSERT INTO mp_developer.developer_org(id,tenant_id,org_ref,name,owner_user_id)
           VALUES ('{org}','{tenant}','host-session-org','Fixture Org',100103);
         INSERT INTO mp_miniapp.miniapp(id,tenant_id,org_id,app_id,name) VALUES
           ('{profile_app}','{tenant}','{org}','host-session-profile','Profile'),
           ('{other_app}','{tenant}','{org}','host-session-other','Other');
         INSERT INTO mp_auth.openid_mapping(user_id,miniapp_id,openid) VALUES
           ('{user}','{profile_app}','o_AAAAAAAAAAAAAAAAAAAAAAAAAA'),
           ('{user}','{other_app}','o_BBBBBBBBBBBBBBBBBBBBBBBBBB');
         INSERT INTO mp_auth.consent(tenant_id,user_id,miniapp_id,scopes) VALUES
           ('{tenant}','{user}','{profile_app}',ARRAY['openid','profile']),
           ('{tenant}','{user}','{other_app}',ARRAY['openid']);
         INSERT INTO mp_auth.oauth_client(tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events) VALUES
           ('{tenant}','{profile_app}','production','profile-client','https://profile.example.test/webhook',ARRAY['user.profile.updated']),
           ('{tenant}','{other_app}','production','other-client','https://other.example.test/webhook',ARRAY['user.profile.updated']);"
    )).unwrap();
}

/// Checks stable mapping, profile updates, plan policy, and restricted role issuance.
#[test]
fn should_map_host_users_and_persist_only_the_scoped_token_digest() {
    let url = pg_test_db::fresh_database_url("host_session_repository");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    let native = Uuid::now_v7();
    let plan = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_plan(id,name,auth_tier) VALUES ('{plan}','Host Session','basic');
         INSERT INTO public.tenants(id,name,domain,plan_id)
           VALUES ('{tenant}','Host Session','host-session.example','{plan}');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source) VALUES
           ('{host}','{tenant}','session-primary','Primary',ARRAY['web'],'host'),
           ('{sibling}','{tenant}','session-sibling','Sibling',ARRAY['web'],'host'),
           ('{native}','{tenant}','session-native','Native',ARRAY['web'],'native');"
    )).unwrap();
    let mut connection = PgConnection::establish(&url).unwrap();
    connection.batch_execute("SET ROLE mp_auth_app").unwrap();
    let scope = |host_app_id| DeviceScope {
        tenant_id: tenant,
        host_app_id,
    };
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let write =
        |connection: &mut PgConnection, host_app_id, host_user_id, nickname, phone, ttl_secs| {
            HostSessionRepository::issue(
                connection,
                scope(host_app_id),
                HostSessionRequest {
                    host_user_id,
                    ttl_secs,
                    profile: Some(HostUserProfile {
                        nickname,
                        avatar_url: "https://avatar.example.test/image.png",
                        phone,
                    }),
                },
                now,
            )
        };
    let first = write(
        &mut connection,
        host,
        "host-user",
        "First",
        Some("+8619900000001"),
        None,
    )
    .unwrap();
    assert_eq!(first.expires_at, now + Duration::days(7));
    assert!(first.token.expose().starts_with("mphu_"));
    let user_sql =
        "SELECT id,user_ref FROM mp_auth.mp_user WHERE tenant_id = $1 AND host_app_id = $2 AND host_user_id = 'host-user'";
    let user = diesel::sql_query(user_sql)
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(host)
        .get_result::<UserRef>(&mut owner)
        .unwrap();
    assert_eq!(
        PublicIdKind::EndUser.decode(&user.user_ref),
        Some(user.id.as_u128())
    );
    seed_profile_subscriptions(&mut owner, tenant, user.id);
    let basic = diesel::sql_query(
        "SELECT nickname = 'First' AND avatar_url = 'https://avatar.example.test/image.png'
             AND phone_e164 IS NULL AS ok FROM mp_auth.mp_user WHERE id = $1",
    )
    .bind::<SqlUuid, _>(user.id)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(basic.ok);
    owner
        .batch_execute(&format!(
            "UPDATE mp_saas.tenant_plan SET auth_tier = 'standard' WHERE id = '{plan}'",
        ))
        .unwrap();
    assert!(matches!(
        write(
            &mut connection,
            host,
            "host-user",
            "Ignored",
            Some("555"),
            None
        ),
        Err(HostSessionError::Invalid("phone"))
    ));
    let second = write(
        &mut connection,
        host,
        "host-user",
        "Second",
        Some("+8619900000001"),
        Some(60 * 86_400),
    )
    .unwrap();
    assert_eq!(second.expires_at, now + Duration::days(30));
    let updated = diesel::sql_query(
        "SELECT u.nickname = 'Second' AND u.phone_e164 = '+8619900000001'
             AND count(s.id) = 2 AND bool_and(octet_length(s.token_hash) = 32)
             AND bool_or(s.token_hash = $2) AND bool_or(s.token_hash = $3) AS ok
         FROM mp_auth.mp_user u JOIN mp_dist.host_session s ON s.user_id = u.id
              AND s.tenant_id = u.tenant_id AND s.host_app_id = u.host_app_id
         WHERE u.id = $1 GROUP BY u.id",
    )
    .bind::<SqlUuid, _>(user.id)
    .bind::<Binary, _>(first.token.hash().as_slice())
    .bind::<Binary, _>(second.token.hash().as_slice())
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(updated.ok);
    let delivery = "SELECT count(*) = 1 AND bool_and(client_id = 'profile-client'
                      AND event = 'user.profile.updated'
                      AND payload = jsonb_build_object('openid','o_AAAAAAAAAAAAAAAAAAAAAAAAAA',
                                                       'fields',jsonb_build_array('nickname'))) AS ok
                    FROM mp_notify.webhook_delivery";
    let check = diesel::sql_query(delivery)
        .get_result::<Check>(&mut owner)
        .unwrap();
    assert!(check.ok);
    let rollback = connection.transaction::<(), HostSessionError, _>(|conn| {
        write(conn, host, "host-user", "Rollback", None, None)?;
        Err(HostSessionError::Invalid("fixture rollback"))
    });
    assert!(matches!(
        rollback,
        Err(HostSessionError::Invalid("fixture rollback"))
    ));
    assert!(
        diesel::sql_query(delivery)
            .get_result::<Check>(&mut owner)
            .unwrap()
            .ok
    );
    let restored = diesel::sql_query(
        "SELECT u.nickname = 'Second' AND count(s.id) = 2 AS ok
         FROM mp_auth.mp_user u JOIN mp_dist.host_session s ON s.user_id = u.id
         WHERE u.id = $1 GROUP BY u.id",
    )
    .bind::<SqlUuid, _>(user.id)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(restored.ok);

    let sibling_token =
        write(&mut connection, sibling, "host-user", "Sibling", None, None).unwrap();
    assert!(sibling_token.token.expose().starts_with("mphu_"));
    let other = diesel::sql_query(user_sql)
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(sibling)
        .get_result::<UserRef>(&mut owner)
        .unwrap();
    assert_ne!(user.user_ref, other.user_ref);
    let connections: Vec<_> = (0..2)
        .map(|_| {
            let mut conn = PgConnection::establish(&url).unwrap();
            conn.batch_execute("SET ROLE mp_auth_app").unwrap();
            conn
        })
        .collect();
    let barrier = Barrier::new(connections.len());
    std::thread::scope(|threads| {
        let writes: Vec<_> = connections
            .into_iter()
            .map(|mut conn| {
                let barrier = &barrier;
                threads.spawn(move || {
                    barrier.wait();
                    write(&mut conn, host, "parallel-user", "Parallel", None, None).unwrap()
                })
            })
            .collect();
        for thread in writes {
            assert!(thread.join().unwrap().token.expose().starts_with("mphu_"));
        }
    });
    let concurrent = diesel::sql_query(
        "SELECT count(DISTINCT u.id) = 1 AND count(s.id) = 2 AS ok FROM mp_auth.mp_user u
         JOIN mp_dist.host_session s ON s.user_id = u.id
         WHERE u.tenant_id = $1 AND u.host_app_id = $2 AND u.host_user_id = 'parallel-user'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(host)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(concurrent.ok);
    assert!(matches!(
        write(&mut connection, native, "host-user", "Native", None, None),
        Err(HostSessionError::NativeHost)
    ));
    let too_long = "界".repeat(129);
    assert!(matches!(
        write(&mut connection, host, &too_long, "Long", None, None),
        Err(HostSessionError::Invalid("host_user_id"))
    ));
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.mp_user SET state = 'banned' WHERE id = '{}'",
            user.id
        ))
        .unwrap();
    assert!(matches!(
        write(&mut connection, host, "host-user", "Banned", None, None),
        Err(HostSessionError::UserDisabled)
    ));
}
