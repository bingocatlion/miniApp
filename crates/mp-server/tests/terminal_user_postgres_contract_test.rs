//! PostgreSQL and device HTTP contracts for terminal-user state transitions.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{test, web, App};
use chrono::{DateTime, Duration, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::{Bool, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::{
    repository::{
        diesel_impl::{
            device_binding::{DeviceBindingError, DeviceBindingRepository},
            device_key::DeviceScope,
            device_session::{DeviceSessionProof, DeviceSessionRepository},
            host_session::{HostSessionError, HostSessionRepository, HostSessionRequest},
            tenant_tx::TenantTx,
            terminal_user::{TerminalUserRepository, TerminalUserState},
        },
        RepositoryError,
    },
    roles::Surface,
    services::terminal_user::TerminalUserService,
    surfaces::{self, device_session::DeviceSessionVerifier},
    worker::Clock,
};
use serde_json::Value;
use uuid::Uuid;

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    /// Uses the request-time fixture without waiting for wall-clock expiry.
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

/// Verifies immediate R2 enforcement from a separate HTTP connection and durable credentials.
#[actix_web::test]
async fn should_revoke_all_sessions_within_5s_when_user_banned() {
    let url = pg_test_db::fresh_database_url("terminal_user");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let native_host = Uuid::now_v7();
    let first_device = Uuid::now_v7();
    let second_device = Uuid::now_v7();
    let family = Uuid::now_v7();
    let miniapp = Uuid::now_v7();
    let native = Uuid::now_v7();
    let native_device = Uuid::now_v7();
    let role = format!("terminal_user_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_terminal_fixture';
         GRANT mp_auth_app TO {role};
         INSERT INTO public.tenants(id,name,domain) VALUES
           ('{tenant}','Terminal','terminal-user.example'),
           ('{other_tenant}','Other','terminal-other.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source) VALUES
           ('{host}','{tenant}','terminal-host','Terminal',ARRAY['web'],'host'),
           ('{native_host}','{tenant}','terminal-native-host','Native',ARRAY['web'],'native');
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source) VALUES
           ('{native}','{tenant}','native-r2-control','native');
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,user_id) VALUES
           ('{first_device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'),NULL),
           ('{second_device}','{tenant}','{host}',decode(repeat('03',32),'hex'),decode(repeat('02',32),'hex'),NULL),
           ('{native_device}','{tenant}','{native_host}',decode(repeat('04',32),'hex'),decode(repeat('02',32),'hex'),'{native}');"
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted
        .set_password(Some("local_terminal_fixture"))
        .unwrap();
    let mut conn = PgConnection::establish(restricted.as_str()).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let now = Utc::now();
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let host_request = || HostSessionRequest {
        host_user_id: "mapped-end-user",
        profile: None,
        ttl_secs: None,
    };
    let host_token = HostSessionRepository::issue(&mut conn, scope, host_request(), now).unwrap();
    let binding = |conn: &mut PgConnection, device, hash: &[u8; 32]| {
        DeviceBindingRepository::issue(conn, scope, device, &[2; 32], Some(hash), "production", now)
    };
    let first = binding(&mut conn, first_device, &host_token.token.hash()).unwrap();
    let second = binding(&mut conn, second_device, &host_token.token.hash()).unwrap();
    let native_session = DeviceSessionRepository::issue(
        &mut conn,
        DeviceScope {
            tenant_id: tenant,
            host_app_id: native_host,
        },
        DeviceSessionProof {
            device_key_id: native_device,
            public_key: &[2; 32],
            host_session_id: None,
            host_key_environment: "production",
        },
        now,
    )
    .unwrap();
    let user = first.user_id.unwrap();
    assert_eq!(second.user_id, Some(user));
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.consent(tenant_id,user_id,miniapp_id,scopes) VALUES
           ('{tenant}','{user}','{miniapp}',ARRAY['profile']),
           ('{tenant}','{native}','{miniapp}',ARRAY['profile']);
         INSERT INTO mp_auth.refresh_family(id,tenant_id,user_id,client_id,device_key_id,absolute_expires_at)
         VALUES ('{family}','{tenant}','{user}','client','{first_device}',now()+interval '90 days');
         INSERT INTO mp_auth.access_token(token_hash,tenant_id,kind,user_id,client_id,scopes,refresh_family_id,expires_at) VALUES
           (decode(repeat('01',32),'hex'),'{tenant}','user','{user}','client',ARRAY['profile'],'{family}',now()+interval '15 minutes'),
           (decode(repeat('02',32),'hex'),'{tenant}','user','{user}','client',ARRAY['profile'],NULL,now()+interval '15 minutes'),
           (decode(repeat('03',32),'hex'),'{tenant}','user','{native}','client',ARRAY['profile'],NULL,now()+interval '15 minutes');"
    )).unwrap();

    let verifier = DeviceSessionVerifier::new(
        pool.clone(),
        Arc::new(FixedClock(now + Duration::seconds(1))),
    );
    let users = TerminalUserService::new(pool, Arc::new(FixedClock(now)));
    #[cfg(feature = "redis-cache")]
    let (verifier, users, mut redis, hints, access_hints) = {
        use mp_infra::cache::{CacheClient, CacheKeyspace};
        use mp_server::monitoring::SystemMetrics;

        let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let namespace = format!("mp:terminal-r2:{}:", Uuid::new_v4());
        let cache = CacheClient::open(
            &redis_url,
            CacheKeyspace::new("test", Some(&namespace)).unwrap(),
        )
        .unwrap();
        let mut redis = cache.connect().await.unwrap();
        let metrics = Arc::new(SystemMetrics::default());
        let hints = [&first, &second, &native_session]
            .map(|session| format!("mp:dv:{}", hex::encode(session.token.hash())));
        let access_hints = ["01", "02", "03"].map(|byte| format!("mp:at:{}", byte.repeat(32)));
        for address in &access_hints {
            redis
                .set(address, b"credential binding", Some(60))
                .await
                .unwrap();
        }
        (
            verifier.with_redis(cache.clone(), metrics.clone()),
            users.with_redis(cache, metrics),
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
                );
            }),
    )
    .await;
    let request = |token: &str| {
        test::TestRequest::get()
            .uri("/oauth2/session")
            .insert_header(("Authorization", format!("Device {token}")))
            .to_request()
    };
    assert!(test::call_service(&app, request(first.token.expose()))
        .await
        .status()
        .is_success());
    let transition = |conn: &mut PgConnection, target| {
        TerminalUserRepository::transition(conn, tenant, user, target, now)
    };
    let delete_host_sessions = |conn: &mut PgConnection| -> Result<usize, RepositoryError> {
        Ok(
            diesel::sql_query("SELECT mp_auth.delete_disabled_user_host_sessions($1, $2)")
                .bind::<SqlUuid, _>(tenant)
                .bind::<SqlUuid, _>(user)
                .execute(conn)?,
        )
    };
    assert!(TenantTx::run(&mut conn, other_tenant, delete_host_sessions).is_err());
    TenantTx::run(&mut conn, tenant, delete_host_sessions).unwrap();
    assert!(test::call_service(&app, request(first.token.expose()))
        .await
        .status()
        .is_success());
    assert!(matches!(
        TerminalUserRepository::transition(
            &mut conn,
            other_tenant,
            user,
            TerminalUserState::Banned,
            now
        ),
        Err(RepositoryError::NotFound(_))
    ));
    let rollback = conn.transaction::<(), RepositoryError, _>(|conn| {
        assert!(transition(conn, TerminalUserState::Banned)?);
        Err(RepositoryError::Internal("fixture rollback".into()))
    });
    assert!(
        matches!(rollback, Err(RepositoryError::Internal(message)) if message == "fixture rollback")
    );
    assert!(test::call_service(&app, request(first.token.expose()))
        .await
        .status()
        .is_success());
    let no_jobs = diesel::sql_query("SELECT count(*) = 0 AS ok FROM mp_auth.revocation_job")
        .get_result::<Check>(&mut owner)
        .unwrap();
    assert!(no_jobs.ok);

    #[cfg(feature = "redis-cache")]
    {
        for (session, address) in [&first, &second, &native_session].into_iter().zip(&hints) {
            assert_eq!(
                test::call_service(&app, request(session.token.expose()))
                    .await
                    .status()
                    .as_u16(),
                200
            );
            assert!(redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_some());
        }
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job ADD CONSTRAINT reject_r2_cache_fixture
             CHECK (reason <> 'user_banned') NOT VALID",
            )
            .unwrap();
        assert!(users
            .transition(tenant, user, TerminalUserState::Banned)
            .await
            .is_err());
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job DROP CONSTRAINT reject_r2_cache_fixture",
            )
            .unwrap();
        for address in hints.iter().chain(&access_hints) {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_some(),
                "R2 rollback must keep already cached credentials"
            );
        }
    }
    assert!(users
        .transition(tenant, user, TerminalUserState::Banned)
        .await
        .unwrap());
    #[cfg(feature = "redis-cache")]
    {
        for address in &hints[..2] {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "R2 ban must remove every revoked session hint before returning"
            );
        }
        assert!(redis
            .get::<Option<String>>(&hints[2])
            .await
            .unwrap()
            .is_some());
        for address in &access_hints[..2] {
            assert!(redis.get::<Option<String>>(address).await.unwrap().is_none(),
                "R2 ban must remove family-bound and standalone access-token hints before returning");
        }
        assert!(
            redis
                .get::<Option<String>>(&access_hints[2])
                .await
                .unwrap()
                .is_some(),
            "R2 must keep another user's access token in the same tenant"
        );
    }
    assert!(!users
        .transition(tenant, user, TerminalUserState::Banned)
        .await
        .unwrap());
    for issued in [&first, &second] {
        let response = test::call_service(&app, request(issued.token.expose())).await;
        assert_eq!(response.status().as_u16(), 401);
        let body: Value = test::read_body_json(response).await;
        assert_eq!(body["code"], 3414);
    }
    assert!(matches!(
        HostSessionRepository::issue(&mut conn, scope, host_request(), now),
        Err(HostSessionError::UserDisabled)
    ));
    let affected = diesel::sql_query(format!(
        "SELECT
          (SELECT count(*) FROM mp_auth.revocation_job
           WHERE tenant_id='{tenant}' AND reason='user_banned' AND scope=jsonb_build_object('user_id','{user}'::uuid)
             AND state='done' AND done_at IS NOT NULL) = 1
          AND (SELECT count(*) FROM mp_auth.device_session WHERE user_id='{user}' AND revoked_at IS NOT NULL) = 2
          AND (SELECT count(*) FROM mp_auth.device_key
               WHERE id IN ('{first_device}','{second_device}') AND user_id IS NULL AND bound_host_session_id IS NULL) = 2
          AND (SELECT count(*) FROM mp_auth.refresh_family WHERE id='{family}' AND state='revoked' AND revoked_reason='user_banned') = 1
          AND (SELECT count(*) FROM mp_auth.access_token WHERE user_id='{user}' AND revoked_at IS NOT NULL) = 2
          AND (SELECT count(*) FROM mp_auth.consent WHERE user_id='{user}' AND revoked_at IS NOT NULL) = 1
          AND (SELECT count(*) FROM mp_auth.consent WHERE user_id='{native}' AND revoked_at IS NULL) = 1
          AND (SELECT count(*) FROM mp_auth.access_token WHERE user_id='{native}' AND revoked_at IS NULL) = 1
          AND (SELECT count(*) FROM mp_dist.host_session WHERE user_id='{user}') = 0 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(affected.ok);

    assert!(transition(&mut conn, TerminalUserState::Active).unwrap());
    assert!(!transition(&mut conn, TerminalUserState::Active).unwrap());
    assert!(matches!(
        binding(&mut conn, first_device, &host_token.token.hash()),
        Err(DeviceBindingError::InvalidBinding)
    ));
    let still_revoked = test::call_service(&app, request(first.token.expose())).await;
    assert_eq!(still_revoked.status().as_u16(), 401);
    let fresh = HostSessionRepository::issue(&mut conn, scope, host_request(), now).unwrap();
    let rebound = binding(&mut conn, first_device, &fresh.token.hash()).unwrap();
    assert_eq!(rebound.user_id, Some(user));
    owner
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{host}'",
        ))
        .unwrap();
    assert!(transition(&mut conn, TerminalUserState::Banned).unwrap());
    owner
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='active' WHERE id='{host}'",
        ))
        .unwrap();
    assert!(transition(&mut conn, TerminalUserState::Active).unwrap());
    assert!(matches!(
        binding(&mut conn, first_device, &fresh.token.hash()),
        Err(DeviceBindingError::InvalidBinding)
    ));
    let stale = test::call_service(&app, request(rebound.token.expose())).await;
    assert_eq!(stale.status().as_u16(), 401);

    assert!(users
        .transition(tenant, native, TerminalUserState::Deleted)
        .await
        .unwrap());
    #[cfg(feature = "redis-cache")]
    assert!(
        redis
            .get::<Option<String>>(&hints[2])
            .await
            .unwrap()
            .is_none(),
        "R2 delete must remove the user's revoked session hint before returning"
    );
    #[cfg(feature = "redis-cache")]
    assert!(
        redis
            .get::<Option<String>>(&access_hints[2])
            .await
            .unwrap()
            .is_none(),
        "R2 delete must evict the deleted user's access-token hint before returning"
    );
    let deleted_session = test::call_service(&app, request(native_session.token.expose())).await;
    assert_eq!(deleted_session.status().as_u16(), 401);
    assert_eq!(
        test::read_body_json::<Value, _>(deleted_session).await["code"],
        3414
    );
    assert!(!users
        .transition(tenant, native, TerminalUserState::Deleted)
        .await
        .unwrap());
    assert!(matches!(
        TerminalUserRepository::transition(
            &mut conn,
            tenant,
            native,
            TerminalUserState::Active,
            now
        ),
        Err(RepositoryError::Validation(_))
    ));
    let deleted = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.mp_user WHERE id='{native}' AND state='deleted' AND deleted_at IS NOT NULL) = 1
          AND (SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id='{tenant}'
            AND reason='user_deleted' AND scope=jsonb_build_object('user_id','{native}'::uuid) AND state='done') = 1
          AND (SELECT count(*) FROM mp_auth.consent WHERE user_id='{native}' AND revoked_at IS NOT NULL) = 1
          AND (SELECT count(*) FROM mp_auth.access_token WHERE user_id='{native}' AND revoked_at IS NOT NULL) = 1 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(deleted.ok);
}
