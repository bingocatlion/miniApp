//! PostgreSQL contracts for platform device sessions (CT-33).
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Binary, Bool, Timestamptz, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use mp_server::repository::{
    diesel_impl::{
        device_binding::{DeviceBindingError, DeviceBindingRepository},
        device_key::DeviceScope,
        device_session::{DeviceSessionProof, DeviceSessionRepository},
    },
    RepositoryError,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// A verified native login upgrades only the exact anonymous device and invalidates its old tokens.
#[test]
fn should_bind_authenticated_native_account_and_retire_anonymous_sessions() {
    let url = pg_test_db::fresh_database_url("native_account_device_binding");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant_id = Uuid::now_v7();
    let host_app_id = Uuid::now_v7();
    let mapped_host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    let mapped_device = Uuid::now_v7();
    let user = Uuid::now_v7();
    let rival = Uuid::now_v7();
    let banned_user = Uuid::now_v7();
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain)
             VALUES ('{tenant_id}','Native','native-binding.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source) VALUES
             ('{host_app_id}','{tenant_id}','native-binding-host','Native',ARRAY['web'],'native'),
             ('{mapped_host}','{tenant_id}','mapped-binding-host','Mapped',ARRAY['web'],'host');
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source,state) VALUES
             ('{user}','{tenant_id}','native-binding-user','native','active'),
             ('{rival}','{tenant_id}','native-binding-rival','native','active'),
             ('{banned_user}','{tenant_id}','native-binding-banned','native','banned');
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key) VALUES
             ('{device}','{tenant_id}','{host_app_id}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex')),
             ('{sibling}','{tenant_id}','{host_app_id}',decode(repeat('03',32),'hex'),decode(repeat('02',32),'hex')),
             ('{mapped_device}','{tenant_id}','{mapped_host}',decode(repeat('04',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();

    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
    let mut issue = |host_app_id, device_key_id| {
        DeviceSessionRepository::issue(
            &mut conn,
            DeviceScope {
                tenant_id,
                host_app_id,
            },
            DeviceSessionProof {
                device_key_id,
                public_key: &[2; 32],
                host_session_id: None,
                host_key_environment: "sandbox",
            },
            now,
        )
        .unwrap()
        .token
    };
    let anonymous = issue(host_app_id, device);
    let second = issue(host_app_id, device);
    let sibling_token = issue(host_app_id, sibling);
    let mapped_token = issue(mapped_host, mapped_device);
    let binding_of = |conn: &mut PgConnection, token: &OpaqueToken| {
        DeviceSessionRepository::lookup(conn, token.expose(), now)
            .unwrap()
            .unwrap()
    };
    let binding = binding_of(&mut conn, &anonymous);
    let second_binding = binding_of(&mut conn, &second);
    let mapped_binding = binding_of(&mut conn, &mapped_token);
    for (binding, digest, target) in [
        (binding, sibling_token.hash(), user),
        (mapped_binding, mapped_token.hash(), user),
        (binding, anonymous.hash(), banned_user),
    ] {
        assert!(matches!(
            DeviceBindingRepository::bind_authenticated_native(
                &mut conn, binding, &digest, target, now
            ),
            Err(DeviceBindingError::InvalidBinding)
        ));
    }
    assert_eq!(binding_of(&mut conn, &anonymous).user_id, None);

    let barrier = std::sync::Barrier::new(2);
    let competing = [
        (binding, anonymous.hash(), user),
        (second_binding, second.hash(), rival),
    ];
    let results = std::thread::scope(|threads| {
        competing
            .map(|(binding, digest, target)| {
                let url = &url;
                let barrier = &barrier;
                threads.spawn(move || {
                    let mut connection = PgConnection::establish(url).unwrap();
                    connection.batch_execute("SET ROLE mp_auth_app").unwrap();
                    barrier.wait();
                    let result = DeviceBindingRepository::bind_authenticated_native(
                        &mut connection,
                        binding,
                        &digest,
                        target,
                        now,
                    );
                    (target, result)
                })
            })
            .map(|thread| thread.join().unwrap())
    });
    let [(target_a, first), (target_b, second_result)] = results;
    let (winner, next) = match (first, second_result) {
        (Ok(issued), Err(DeviceBindingError::InvalidBinding)) => (target_a, issued),
        (Err(DeviceBindingError::InvalidBinding), Ok(issued)) => (target_b, issued),
        other => panic!("one native account must win the device binding: {other:?}"),
    };
    assert_eq!(next.user_id, Some(winner));
    assert_eq!(binding_of(&mut conn, &next.token).user_id, Some(winner));
    let renewed = DeviceBindingRepository::issue(
        &mut conn,
        DeviceScope {
            tenant_id,
            host_app_id,
        },
        device,
        &[2; 32],
        None,
        "sandbox",
        now,
    )
    .unwrap();
    assert_eq!(binding_of(&mut conn, &renewed.token).user_id, Some(winner));
    for token in [&anonymous, &second] {
        assert!(
            DeviceSessionRepository::lookup(&mut conn, token.expose(), now)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(binding_of(&mut conn, &sibling_token).user_id, None);
    assert!(matches!(
        DeviceBindingRepository::bind_authenticated_native(
            &mut conn,
            binding,
            &anonymous.hash(),
            user,
            now
        ),
        Err(DeviceBindingError::InvalidBinding)
    ));
    assert!(diesel::sql_query(
        "SELECT host_key_environment = 'sandbox' AS ok FROM mp_auth.device_session WHERE token_hash = $1"
    )
    .bind::<Binary, _>(next.token.hash().as_slice())
    .get_result::<Check>(&mut owner).unwrap().ok);
}

/// Rejects a previously accepted Device credential one second past its lifetime.
#[actix_web::test]
async fn should_return_3414_when_session_expired_by_1s() {
    use std::{
        collections::BTreeSet,
        sync::{Arc, Mutex},
    };

    use actix_web::{test, web, App};
    use chrono::DateTime;
    use diesel::r2d2::{ConnectionManager, Pool};
    use mp_server::{
        roles::Surface, surfaces, surfaces::device_session::DeviceSessionVerifier, worker::Clock,
    };
    use serde_json::Value;

    struct TestClock(Mutex<DateTime<Utc>>);

    impl Clock for TestClock {
        /// Returns the instant selected by the request fixture.
        fn now(&self) -> DateTime<Utc> {
            *self.0.lock().unwrap()
        }
    }

    let url = pg_test_db::fresh_database_url("device_session_http_expiry");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant_id = Uuid::now_v7();
    let host_app_id = Uuid::now_v7();
    let device_key_id = Uuid::now_v7();
    let role = format!("device_session_expiry_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_expiry_fixture';
         GRANT mp_auth_app TO {role};
         INSERT INTO public.tenants (id,name,domain)
           VALUES ('{tenant_id}','Expiry','device-session-expiry.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
           VALUES ('{host_app_id}','{tenant_id}','expiry-host','Expiry',ARRAY['web']);
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key)
           VALUES ('{device_key_id}','{tenant_id}','{host_app_id}',
                   decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'));"
        ))
        .unwrap();
    let issued = DeviceSessionRepository::issue(
        &mut owner,
        DeviceScope {
            tenant_id,
            host_app_id,
        },
        DeviceSessionProof {
            device_key_id,
            public_key: &[2; 32],
            host_session_id: None,
            host_key_environment: "production",
        },
        Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap(),
    )
    .unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted
        .set_password(Some("local_expiry_fixture"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let clock = Arc::new(TestClock(Mutex::new(
        issued.expires_at - Duration::seconds(1),
    )));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(DeviceSessionVerifier::new(
                pool,
                clock.clone(),
            )))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::OAuth]),
                    &surfaces::SurfaceChains::offline(),
                    surfaces::mount_all,
                );
            }),
    )
    .await;
    let token = format!("Device {}", issued.token.expose());
    let request = || {
        test::TestRequest::get()
            .uri("/oauth2/session")
            .insert_header(("Authorization", token.as_str()))
    };
    let active = test::call_service(&app, request().to_request()).await;
    assert_eq!(active.status().as_u16(), 200);
    assert_eq!(active.headers().get("Cache-Control").unwrap(), "no-store");
    let active: Value = test::read_body_json(active).await;
    assert!(active["data"].get("user_ref").is_none());
    assert!(!active.to_string().contains(&device_key_id.to_string()));

    let duplicate = request()
        .append_header(("Authorization", token.as_str()))
        .to_request();
    let duplicate = test::call_service(&app, duplicate).await;
    assert_eq!(duplicate.status().as_u16(), 401);
    let duplicate: Value = test::read_body_json(duplicate).await;
    assert_eq!(duplicate["code"], 3414);

    *clock.0.lock().unwrap() = issued.expires_at + Duration::seconds(1);
    let expired = test::call_service(&app, request().to_request()).await;
    assert_eq!(expired.status().as_u16(), 401);
    let expired: Value = test::read_body_json(expired).await;
    assert_eq!(expired["code"], 3414);
}

/// Retires a native device's session family and preserves its registration.
#[actix_web::test]
async fn should_log_out_only_the_native_device_and_keep_its_enrollment() {
    use std::{collections::BTreeSet, sync::Arc};

    use actix_web::{test, web, App};
    use diesel::r2d2::{ConnectionManager, Pool};
    use mp_server::{
        roles::Surface, surfaces, surfaces::device_session::DeviceSessionVerifier,
        worker::SystemClock,
    };
    use serde_json::{json, Value};

    let url = pg_test_db::fresh_database_url("native_device_logout");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let mapped_host = Uuid::now_v7();
    let user = Uuid::now_v7();
    let mapped_user = Uuid::now_v7();
    let mapped_host_session = Uuid::now_v7();
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    let mapped_device = Uuid::now_v7();
    let first_family = Uuid::now_v7();
    let second_family = Uuid::now_v7();
    let role = format!("native_device_logout_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_logout_fixture';
         GRANT mp_auth_app TO {role};
         INSERT INTO public.tenants (id,name,domain)
           VALUES ('{tenant}','Native logout','native-logout.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source)
           VALUES ('{host}','{tenant}','native-logout','Native',ARRAY['web'],'native'),
                  ('{mapped_host}','{tenant}','mapped-logout','Mapped',ARRAY['web'],'host');
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source,host_app_id,host_user_id)
           VALUES ('{user}','{tenant}','native-logout-user','native',NULL,NULL),
                  ('{mapped_user}','{tenant}','mapped-logout-user','host','{mapped_host}','host-user');
         INSERT INTO mp_dist.host_session (id,tenant_id,host_app_id,user_id,host_user_id,token_hash,expires_at)
           VALUES ('{mapped_host_session}','{tenant}','{mapped_host}','{mapped_user}','host-user',
                   decode(repeat('12',32),'hex'),now()+interval '1 day');
         INSERT INTO mp_auth.device_key
            (id,tenant_id,host_app_id,user_id,bound_host_session_id,device_hash,public_key)
           VALUES ('{first}','{tenant}','{host}','{user}',NULL,decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex')),
                  ('{second}','{tenant}','{host}','{user}',NULL,decode(repeat('02',32),'hex'),decode(repeat('02',32),'hex')),
                  ('{mapped_device}','{tenant}','{mapped_host}','{mapped_user}','{mapped_host_session}',
                   decode(repeat('03',32),'hex'),decode(repeat('02',32),'hex'));
         INSERT INTO mp_auth.refresh_family (id,tenant_id,user_id,client_id,device_key_id,absolute_expires_at)
           VALUES ('{first_family}','{tenant}','{user}','logout.sdk','{first}',now()+interval '1 day'),
                  ('{second_family}','{tenant}','{user}','logout.sdk','{second}',now()+interval '1 day');
         INSERT INTO mp_auth.access_token (token_hash,tenant_id,kind,user_id,client_id,scopes,refresh_family_id,expires_at)
           VALUES (decode(repeat('10',32),'hex'),'{tenant}','user','{user}','logout.sdk',ARRAY['openid'],'{first_family}',now()+interval '15 minutes'),
                  (decode(repeat('11',32),'hex'),'{tenant}','user','{user}','logout.sdk',ARRAY['openid'],'{second_family}',now()+interval '15 minutes');
         INSERT INTO mp_dist.manifest_token (token_hash,tenant_id,host_app_id,device_key_id,expires_at)
           VALUES (decode(repeat('13',32),'hex'),'{tenant}','{host}','{first}',now()+interval '1 day');"
    )).unwrap();
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let mut issue = |host_app_id, device_key_id, host_session_id| {
        DeviceSessionRepository::issue(
            &mut owner,
            DeviceScope {
                tenant_id: tenant,
                host_app_id,
            },
            DeviceSessionProof {
                device_key_id,
                public_key: &[2; 32],
                host_session_id,
                host_key_environment: "production",
            },
            now,
        )
        .unwrap()
    };
    let first_session = issue(host, first, None);
    let sibling_session = issue(host, first, None);
    let second_session = issue(host, second, None);
    let mapped_session = issue(mapped_host, mapped_device, Some(mapped_host_session));
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted
        .set_password(Some("local_logout_fixture"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let verifier = DeviceSessionVerifier::new(pool, Arc::new(SystemClock));
    #[cfg(feature = "redis-cache")]
    let (verifier, mut redis, session_hints, access_hints) = {
        use mp_infra::cache::{CacheClient, CacheKeyspace};
        use mp_server::monitoring::SystemMetrics;

        let url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let namespace = format!("mp:native-logout:{}:", Uuid::new_v4());
        let cache =
            CacheClient::open(&url, CacheKeyspace::new("test", Some(&namespace)).unwrap()).unwrap();
        let mut redis = cache.connect().await.unwrap();
        let hints = [
            &first_session,
            &sibling_session,
            &second_session,
            &mapped_session,
        ]
        .map(|session| format!("mp:dv:{}", hex::encode(session.token.hash())));
        let access_hints = ["10", "11"].map(|byte| format!("mp:at:{}", byte.repeat(32)));
        for address in &access_hints {
            redis
                .set(address, b"credential binding", Some(60))
                .await
                .unwrap();
        }
        (
            verifier.with_redis(cache, Arc::new(SystemMetrics::default())),
            redis,
            hints,
            access_hints,
        )
    };
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(verifier))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::OAuth]),
                    &surfaces::SurfaceChains::offline(),
                    surfaces::mount_all,
                )
            }),
    )
    .await;
    let request = |token: &OpaqueToken| {
        test::TestRequest::post()
            .uri("/oauth2/session:logout")
            .insert_header(("Authorization", format!("Device {}", token.expose())))
            .set_json(json!({}))
            .to_request()
    };
    let denied = test::call_service(&app, request(&mapped_session.token)).await;
    assert_eq!(denied.status().as_u16(), 403);
    #[cfg(feature = "redis-cache")]
    {
        for (session, address) in [
            &first_session,
            &sibling_session,
            &second_session,
            &mapped_session,
        ]
        .into_iter()
        .zip(&session_hints)
        {
            let lookup = test::TestRequest::get()
                .uri("/oauth2/session")
                .insert_header((
                    "Authorization",
                    format!("Device {}", session.token.expose()),
                ))
                .to_request();
            let current = test::call_service(&app, lookup).await;
            assert_eq!(current.status().as_u16(), 200);
            assert!(redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_some());
        }
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job ADD CONSTRAINT reject_logout_cache_fixture
             CHECK (reason <> 'device_logout') NOT VALID",
            )
            .unwrap();
        let rejected = test::call_service(&app, request(&first_session.token)).await;
        assert_eq!(rejected.status().as_u16(), 503);
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job DROP CONSTRAINT reject_logout_cache_fixture",
            )
            .unwrap();
        for address in session_hints.iter().chain(&access_hints) {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_some(),
                "rolling back logout must retain active device and access-token hints"
            );
        }
    }
    let response = test::call_service(&app, request(&first_session.token)).await;
    assert_eq!(response.status().as_u16(), 200);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 0);
    #[cfg(feature = "redis-cache")]
    {
        assert!(
            redis
                .get::<Option<String>>(&access_hints[0])
                .await
                .unwrap()
                .is_none(),
            "native logout must evict the revoked access-token hint before returning"
        );
        assert!(
            redis
                .get::<Option<String>>(&access_hints[1])
                .await
                .unwrap()
                .is_some(),
            "native logout must retain access-token hints for other devices"
        );
        for address in &session_hints[..2] {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "native logout must evict every revoked device-session hint before returning"
            );
        }
        for address in &session_hints[2..] {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_some(),
                "native logout must preserve session hints for other devices"
            );
        }
    }
    for expired in [&first_session, &sibling_session] {
        assert!(
            DeviceSessionRepository::lookup(&mut owner, expired.token.expose(), now)
                .unwrap()
                .is_none()
        );
    }
    for active in [&second_session, &mapped_session] {
        assert!(
            DeviceSessionRepository::lookup(&mut owner, active.token.expose(), now)
                .unwrap()
                .is_some()
        );
    }
    let replay = test::call_service(&app, request(&first_session.token)).await;
    assert_eq!(replay.status().as_u16(), 401);
    let changed = diesel::sql_query(format!(
        "SELECT EXISTS (SELECT 1 FROM mp_auth.device_key WHERE id = '{first}'
          AND user_id IS NULL AND state = 'active' AND public_key = decode(repeat('02',32),'hex'))
         AND EXISTS (SELECT 1 FROM mp_auth.device_key WHERE id = '{second}' AND user_id = '{user}')
         AND EXISTS (SELECT 1 FROM mp_auth.refresh_family WHERE id = '{first_family}' AND state = 'revoked')
         AND EXISTS (SELECT 1 FROM mp_auth.refresh_family WHERE id = '{second_family}' AND state = 'active')
         AND EXISTS (SELECT 1 FROM mp_auth.access_token WHERE refresh_family_id = '{first_family}' AND revoked_at IS NOT NULL)
         AND EXISTS (SELECT 1 FROM mp_auth.access_token WHERE refresh_family_id = '{second_family}' AND revoked_at IS NULL)
         AND EXISTS (SELECT 1 FROM mp_dist.manifest_token WHERE device_key_id = '{first}' AND revoked_at IS NULL)
         AND (SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id = '{tenant}' AND state = 'done') = 1 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(changed.ok);
}

/// Verifies issuer provenance, hash-only storage, host isolation, expiry and revocation.
#[test]
fn should_issue_hash_only_daily_device_sessions_and_reject_revoked_devices() {
    let url = pg_test_db::fresh_database_url("platform_device_session");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant_id = Uuid::now_v7();
    let host_app_id = Uuid::now_v7();
    let other_host = Uuid::now_v7();
    let device_key_id = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant_id}','First','device-session.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms) VALUES
           ('{host_app_id}','{tenant_id}','session-host','First',ARRAY['web']),
           ('{other_host}','{tenant_id}','other-session-host','Other',ARRAY['web']);
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{device_key_id}','{tenant_id}','{host_app_id}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let scope = DeviceScope {
        tenant_id,
        host_app_id,
    };
    let proof = |key| DeviceSessionProof {
        device_key_id,
        public_key: key,
        host_session_id: None,
        host_key_environment: "sandbox",
    };
    let issued = DeviceSessionRepository::issue(&mut conn, scope, proof(&[2; 32]), now).unwrap();
    assert!(issued.token.expose().starts_with("mpdv_"));
    assert!(!format!("{issued:?}").contains(issued.token.expose()));
    assert_eq!(issued.expires_at, now + Duration::hours(24));
    let binding = DeviceSessionRepository::lookup(&mut conn, issued.token.expose(), now)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            binding.tenant_id,
            binding.host_app_id,
            binding.device_key_id
        ),
        (tenant_id, host_app_id, device_key_id)
    );
    assert_eq!(
        (binding.created_at, binding.expires_at),
        (now, issued.expires_at)
    );
    assert!(binding.user_id.is_none() && binding.host_session_id.is_none());
    let stored = diesel::sql_query(
        "SELECT octet_length(token_hash) = 32 AND host_key_environment = 'sandbox'
                AND right(tableoid::regclass::text, 8) =
                    to_char(created_at AT TIME ZONE 'UTC', 'YYYYMMDD') AS ok
           FROM mp_auth.device_session WHERE token_hash = $1",
    )
    .bind::<Binary, _>(issued.token.hash().as_slice())
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(stored.ok);
    assert!(
        diesel::sql_query("SELECT count(*) = 0 AS ok FROM mp_auth.device_session")
            .get_result::<Check>(&mut conn)
            .unwrap()
            .ok
    );
    assert!(
        DeviceSessionRepository::lookup(&mut conn, issued.token.expose(), issued.expires_at)
            .unwrap()
            .is_none()
    );
    assert!(
        DeviceSessionRepository::lookup(&mut conn, "mpmt_invalid", now)
            .unwrap()
            .is_none()
    );
    for (scope, key) in [
        (
            DeviceScope {
                tenant_id,
                host_app_id: other_host,
            },
            [2; 32],
        ),
        (scope, [3; 32]),
    ] {
        assert!(matches!(
            DeviceSessionRepository::issue(
                &mut conn,
                scope,
                DeviceSessionProof {
                    device_key_id,
                    public_key: &key,
                    host_session_id: None,
                    host_key_environment: "production",
                },
                now,
            ),
            Err(RepositoryError::NotFound(_))
        ));
    }

    let user = Uuid::now_v7();
    let host_session = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source,host_app_id,host_user_id)
           VALUES ('{user}','{tenant_id}','fixture-device-user','host','{host_app_id}','device-user');
         INSERT INTO mp_dist.host_session (id,tenant_id,host_app_id,host_user_id,token_hash,user_id,expires_at)
           VALUES ('{host_session}','{tenant_id}','{host_app_id}','device-user',decode(repeat('05',32),'hex'),'{user}',
             '{now}'::timestamptz + interval '2 hours');
         UPDATE mp_auth.device_key SET user_id = '{user}' WHERE id = '{device_key_id}';"
    )).unwrap();
    let orphan = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    diesel::sql_query(
        "INSERT INTO mp_auth.device_session
             (token_hash, tenant_id, device_key_id, user_id, created_at, expires_at)
         VALUES ($1, $2, $3, $4, $5, $5 + interval '24 hours')",
    )
    .bind::<Binary, _>(orphan.hash().as_slice())
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<SqlUuid, _>(device_key_id)
    .bind::<SqlUuid, _>(user)
    .bind::<Timestamptz, _>(now)
    .execute(&mut owner)
    .unwrap();
    assert!(
        DeviceSessionRepository::lookup(&mut conn, orphan.expose(), now)
            .unwrap()
            .is_none(),
        "a host-mapped user must have a linked current host session"
    );
    assert!(matches!(
        DeviceSessionRepository::issue(&mut conn, scope, proof(&[2; 32]), now),
        Err(RepositoryError::NotFound(_))
    ));
    let host_proof = || DeviceSessionProof {
        device_key_id,
        public_key: &[2; 32],
        host_session_id: Some(host_session),
        host_key_environment: "production",
    };
    let host_issued = DeviceSessionRepository::issue(&mut conn, scope, host_proof(), now).unwrap();
    let host_binding = DeviceSessionRepository::lookup(&mut conn, host_issued.token.expose(), now)
        .unwrap()
        .unwrap();
    assert_eq!(
        (host_binding.user_id, host_binding.host_session_id),
        (Some(user), Some(host_session))
    );
    assert!(DeviceSessionRepository::lookup(
        &mut conn,
        host_issued.token.expose(),
        now + Duration::hours(2)
    )
    .unwrap()
    .is_none());
    owner
        .batch_execute(&format!(
            "DELETE FROM mp_dist.host_session WHERE id = '{host_session}'"
        ))
        .unwrap();
    assert!(
        DeviceSessionRepository::lookup(&mut conn, host_issued.token.expose(), now)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        DeviceSessionRepository::issue(&mut conn, scope, host_proof(), now),
        Err(RepositoryError::NotFound(_))
    ));
    assert!(
        DeviceSessionRepository::lookup(&mut conn, issued.token.expose(), now)
            .unwrap()
            .unwrap()
            .user_id
            .is_none()
    );

    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.device_key SET state = 'revoked' WHERE id = '{device_key_id}'"
        ))
        .unwrap();
    assert!(
        DeviceSessionRepository::lookup(&mut conn, issued.token.expose(), now)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        DeviceSessionRepository::issue(&mut conn, scope, proof(&[2; 32]), now),
        Err(RepositoryError::NotFound(_))
    ));
}
