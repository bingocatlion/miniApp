//! Console refresh sessions under the restricted PostgreSQL identity role.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    sync::atomic::{AtomicI64, Ordering},
    sync::Arc,
};

use chrono::{DateTime, Utc};
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    r2d2::{ConnectionManager, Pool},
    sql_types::{Binary, Bool, Uuid as SqlUuid},
};
use mp_server::{
    config::AppConfig,
    db::DbPool,
    errors::ErrorCode,
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    services::auth::console::{Audience, ConsoleJwt},
    surfaces::console::{ConsoleTokenVerifier, JwtConsoleTokens},
    worker::Clock,
};
use uuid::Uuid;

/// The controlled wall clock of a persisted session fixture.
struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(self.0.load(Ordering::Relaxed), 0).unwrap()
    }
}

/// A condition queried directly from PostgreSQL.
#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

const EPOCH: i64 = 1_900_000_000;

/// Disabling or soft-deleting an account must permanently revoke its previous console sessions.
#[actix_web::test]
async fn account_reactivation_does_not_restore_console_sessions() {
    let Fixture {
        mut owner,
        tenant,
        foreign,
        pool,
        clock,
    } = fixture();
    let sessions = PgConsoleSessions::new(pool, clock);
    let first = sessions
        .issue(Audience::Tenant, tenant, 71, true)
        .await
        .unwrap();
    let second = sessions
        .issue(Audience::Tenant, tenant, 71, true)
        .await
        .unwrap();
    let developer = sessions
        .issue(Audience::Dev, tenant, 72, true)
        .await
        .unwrap();
    let other = sessions
        .issue(Audience::Tenant, foreign, 74, true)
        .await
        .unwrap();
    let writer = format!("console_writer_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {writer} NOLOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT USAGE ON SCHEMA mp_platform TO {writer};
             GRANT SELECT (id), UPDATE (is_active, deleted_at) ON public.users TO {writer};"
        ))
        .unwrap();
    let mut update_account = |statement: &str, rollback: bool| {
        owner.transaction::<(), diesel::result::Error, _>(|conn| {
            conn.batch_execute(&format!(
                "SET LOCAL ROLE {writer}; SET LOCAL ab.tenant_id = '{tenant}';"
            ))?;
            assert_eq!(diesel::sql_query(statement).execute(conn)?, 1);
            if rollback {
                return Err(diesel::result::Error::RollbackTransaction);
            }
            Ok(())
        })
    };

    // A rolled-back account change must leave its sessions intact.
    let disable = "UPDATE public.users SET is_active=false WHERE id=71";
    assert!(matches!(
        update_account(disable, true),
        Err(diesel::result::Error::RollbackTransaction)
    ));
    assert!(sessions
        .active_locale(Audience::Tenant, &first.identity)
        .await
        .is_ok());

    for statement in [
        disable,
        "UPDATE public.users SET is_active=true WHERE id=71",
        "UPDATE public.users SET deleted_at=now() WHERE id=72",
        "UPDATE public.users SET deleted_at=NULL WHERE id=72",
    ] {
        update_account(statement, false).unwrap();
    }

    for (audience, grant) in [
        (Audience::Tenant, first),
        (Audience::Tenant, second),
        (Audience::Dev, developer),
    ] {
        assert_eq!(
            sessions.active_locale(audience, &grant.identity).await,
            Err(ErrorCode::TokenInvalid),
            "reactivation must not restore an earlier access credential",
        );
        assert!(matches!(
            sessions.rotate(audience, grant.refresh.expose()).await,
            Err(ErrorCode::TokenInvalid)
        ));
    }
    assert!(sessions
        .rotate(Audience::Tenant, other.refresh.expose())
        .await
        .is_ok());
    let current = sessions
        .issue(Audience::Tenant, tenant, 71, true)
        .await
        .unwrap();
    assert!(sessions
        .active_locale(Audience::Tenant, &current.identity)
        .await
        .is_ok());
}

/// A successful password change preserves its signed session and revokes the user's other sessions.
#[actix_web::test]
async fn password_change_revokes_other_sessions_atomically() {
    use actix_web::{test, web, App, HttpResponse};
    use argon2::{
        password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    };
    use mp_contract::Surface;
    use mp_server::{roles::Surface as RoleSurface, surfaces};
    use serde_json::{json, Value};
    use std::collections::BTreeSet;

    #[derive(QueryableByName)]
    struct PasswordRow {
        #[diesel(sql_type = diesel::sql_types::Text)]
        password_hash: String,
    }

    let Fixture {
        mut owner,
        pool,
        clock,
        ..
    } = fixture();
    let old = "fixture-old-console-password";
    let old_hash = Argon2::default()
        .hash_password(
            old.as_bytes(),
            &SaltString::encode_b64(b"console-change-fixture").unwrap(),
        )
        .unwrap()
        .to_string();
    diesel::sql_query("UPDATE public.users SET password_hash=$1 WHERE id=73")
        .bind::<diesel::sql_types::Text, _>(&old_hash)
        .execute(&mut owner)
        .unwrap();
    let sessions = PgConsoleSessions::new(pool, clock.clone());
    let directory = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from(
        directory.path(),
        &[
            ("JWT_SECRET_DEV".into(), "d".repeat(32)),
            ("JWT_SECRET_TENANT".into(), "t".repeat(32)),
            ("JWT_SECRET_OPS".into(), "o".repeat(32)),
        ]
        .into(),
    )
    .unwrap();
    let jwt = ConsoleJwt::from_config(&config.jwt.console, clock)
        .unwrap()
        .unwrap();
    let current = sessions
        .issue(Audience::Ops, Uuid::nil(), 73, true)
        .await
        .unwrap();
    let other = sessions
        .issue(Audience::Ops, Uuid::nil(), 73, true)
        .await
        .unwrap();
    let unrelated = sessions
        .issue(Audience::Ops, Uuid::nil(), 75, true)
        .await
        .unwrap();
    let token = jwt.issue_access(Audience::Ops, &current.identity).unwrap();
    let other_token = jwt.issue_access(Audience::Ops, &other.identity).unwrap();
    let unrelated_token = jwt
        .issue_access(Audience::Ops, &unrelated.identity)
        .unwrap();
    let mut chains = surfaces::SurfaceChains::offline();
    chains.console.verifier = Arc::new(JwtConsoleTokens::new(jwt, Arc::new(sessions.clone())));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(sessions.clone()))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([RoleSurface::Console]),
                    &chains,
                    |surface, prefix, cfg| {
                        surfaces::mount_all(surface, prefix, cfg);
                        if surface == Surface::Admin {
                            cfg.route(
                                "/user/info",
                                web::get().to(|| async { HttpResponse::Ok().finish() }),
                            );
                        }
                    },
                )
            }),
    )
    .await;
    let change = |existing: &str, new: &str| {
        test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/api/v1/admin/auth/password:change")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .set_json(json!({ "old": existing, "new": new }))
                .to_request(),
        )
    };
    let user_info = |bearer: &str| {
        test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/api/v1/admin/user/info")
                .insert_header(("Authorization", format!("Bearer {bearer}")))
                .to_request(),
        )
    };
    let denied = change("wrong password", "fixture-new-console-password").await;
    assert_eq!(denied.status().as_u16(), 400);
    assert_eq!(test::read_body_json::<Value, _>(denied).await["code"], 1203);

    owner.batch_execute(
        "CREATE FUNCTION public.reject_password_revocations() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN RAISE EXCEPTION 'fixture rejects session invalidation'; END;
         $$;
         CREATE TRIGGER reject_password_revocations BEFORE UPDATE OF revoked_at ON mp_identity.console_session
           FOR EACH ROW WHEN (NEW.user_id=73) EXECUTE FUNCTION public.reject_password_revocations();",
    ).unwrap();
    let rolled_back = change(old, "fixture-new-console-password").await;
    assert_eq!(rolled_back.status().as_u16(), 503);
    assert_eq!(user_info(&other_token).await.status().as_u16(), 200);
    let load_hash = |connection: &mut PgConnection| {
        diesel::sql_query("SELECT password_hash FROM public.users WHERE id=73")
            .get_result::<PasswordRow>(connection)
            .unwrap()
            .password_hash
    };
    assert_eq!(load_hash(&mut owner), old_hash);
    owner
        .batch_execute("DROP TRIGGER reject_password_revocations ON mp_identity.console_session;")
        .unwrap();

    let first_new = "fixture-first-console-password";
    let second_new = "fixture-second-console-password";
    let (first, second) =
        futures_util::future::join(change(old, first_new), change(old, second_new)).await;
    let (accepted, refused, winner) = if first.status().as_u16() == 200 {
        (first, second, first_new)
    } else {
        (second, first, second_new)
    };
    assert_eq!(accepted.status().as_u16(), 200);
    assert_eq!(accepted.headers().get("Cache-Control").unwrap(), "no-store");
    assert_eq!(test::read_body_json::<Value, _>(accepted).await["code"], 0);
    assert_eq!(refused.status().as_u16(), 400);
    assert_eq!(
        test::read_body_json::<Value, _>(refused).await["code"],
        1203
    );
    let saved_hash = load_hash(&mut owner);
    let saved = PasswordHash::new(&saved_hash).unwrap();
    Argon2::default()
        .verify_password(winner.as_bytes(), &saved)
        .unwrap();
    assert!(Argon2::default()
        .verify_password(old.as_bytes(), &saved)
        .is_err());
    assert_eq!(user_info(&token).await.status().as_u16(), 200);
    assert_eq!(user_info(&unrelated_token).await.status().as_u16(), 200);
    let evicted = user_info(&other_token).await;
    assert_eq!(evicted.status().as_u16(), 401);
    assert_eq!(
        test::read_body_json::<Value, _>(evicted).await["code"],
        1102
    );
    assert!(matches!(
        sessions.rotate(Audience::Ops, other.refresh.expose()).await,
        Err(ErrorCode::TokenInvalid)
    ));
    let surviving = sessions
        .rotate(Audience::Ops, current.refresh.expose())
        .await
        .unwrap();
    assert_eq!(surviving.identity.session_id, current.identity.session_id);
}

/// The real console logout route revokes both credentials for the signed session.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_reject_access_token_within_60s_after_logout() {
    use actix_web::{test, web, App, HttpResponse};
    use mp_contract::Surface;
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::{roles::Surface as RoleSurface, surfaces};
    use std::{collections::BTreeSet, time::Duration};

    let Fixture {
        mut owner,
        pool,
        clock,
        ..
    } = fixture();
    let cache = CacheClient::open(
        &std::env::var("MP_TEST_REDIS_URL").expect("local Redis fixture"),
        CacheKeyspace::new(
            "test",
            Some(&format!("mp:console-logout:{}:", Uuid::new_v4())),
        )
        .unwrap(),
    )
    .unwrap();
    let sessions =
        PgConsoleSessions::new(pool.clone(), clock.clone()).with_revocation_cache(cache.clone());
    let config_dir = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from(
        config_dir.path(),
        &[
            ("JWT_SECRET_DEV".into(), "d".repeat(32)),
            ("JWT_SECRET_TENANT".into(), "t".repeat(32)),
            ("JWT_SECRET_OPS".into(), "o".repeat(32)),
        ]
        .into(),
    )
    .unwrap();
    let jwt = || {
        ConsoleJwt::from_config(&config.jwt.console, clock.clone())
            .unwrap()
            .unwrap()
    };
    let tenant = Uuid::nil();
    let current = sessions
        .issue(Audience::Ops, tenant, 73, false)
        .await
        .unwrap();
    let other = sessions
        .issue(Audience::Ops, tenant, 73, true)
        .await
        .unwrap();
    let token = jwt()
        .issue_access(Audience::Ops, &current.identity)
        .unwrap();
    let other_token = jwt().issue_access(Audience::Ops, &other.identity).unwrap();
    let mut chains = surfaces::SurfaceChains::offline();
    chains.console.verifier = Arc::new(JwtConsoleTokens::new(jwt(), Arc::new(sessions.clone())));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(sessions.clone()))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([RoleSurface::Console]),
                    &chains,
                    |surface, prefix, cfg| {
                        surfaces::mount_all(surface, prefix, cfg);
                        if surface == Surface::Admin {
                            cfg.route(
                                "/user/info",
                                web::get().to(|| async { HttpResponse::Ok().finish() }),
                            );
                        }
                    },
                )
            }),
    )
    .await;
    let user_info = |bearer: &str| {
        test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/api/v1/admin/user/info")
                .insert_header(("Authorization", format!("Bearer {bearer}")))
                .to_request(),
        )
    };
    assert_eq!(user_info(&token).await.status().as_u16(), 200);
    let logout = || {
        test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/api/v1/admin/auth/logout")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .to_request(),
        )
    };
    let cache_key = format!(
        "mp:revoked:sid:{tenant}:mp-ops:{}",
        current.identity.session_id
    );
    owner.batch_execute(
        "CREATE FUNCTION public.reject_logout_revocation() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN RAISE EXCEPTION 'fixture rejects durable logout'; END;
         $$;
         CREATE TRIGGER reject_logout_revocation BEFORE UPDATE OF revoked_at ON mp_identity.console_session
           FOR EACH ROW WHEN (NEW.user_id=73) EXECUTE FUNCTION public.reject_logout_revocation();",
    ).unwrap();
    let rolled_back = logout().await;
    assert_eq!(rolled_back.status().as_u16(), 503);
    assert_eq!(user_info(&token).await.status().as_u16(), 200);
    assert_eq!(
        cache
            .connect()
            .await
            .unwrap()
            .get::<Option<String>>(&cache_key)
            .await
            .unwrap(),
        None
    );
    owner
        .batch_execute("DROP TRIGGER reject_logout_revocation ON mp_identity.console_session;")
        .unwrap();

    let response = logout().await;
    assert_eq!(response.status().as_u16(), 200);
    let revoked: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(revoked["code"], 0);
    let marker: Option<String> = cache
        .connect()
        .await
        .unwrap()
        .get(&cache_key)
        .await
        .unwrap();
    assert_eq!(marker.as_deref(), Some("1"));
    let after = user_info(&token).await;
    assert_eq!(after.status().as_u16(), 401);
    assert_eq!(
        test::read_body_json::<serde_json::Value, _>(after).await["code"],
        1102
    );
    assert_eq!(user_info(&other_token).await.status().as_u16(), 200);
    assert!(matches!(
        sessions
            .rotate(Audience::Ops, current.refresh.expose())
            .await,
        Err(ErrorCode::TokenInvalid)
    ));
    let saved = diesel::sql_query(
        "SELECT revoked_at IS NOT NULL AS ok FROM mp_identity.console_session WHERE tenant_id=$1 AND id=$2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(current.identity.session_id)
    .get_result::<Check>(&mut owner).unwrap();
    assert!(saved.ok);

    let offline_database = Pool::builder()
        .max_size(1)
        .min_idle(Some(0))
        .connection_timeout(Duration::from_millis(100))
        .build_unchecked(ConnectionManager::new("postgresql://127.0.0.1:1/postgres"));
    let second_process = PgConsoleSessions::new(offline_database, clock.clone())
        .with_revocation_cache(cache.clone());
    let cache_only = JwtConsoleTokens::new(jwt(), Arc::new(second_process));
    assert!(matches!(
        cache_only.verify(Audience::Ops, &token).await,
        Err(ErrorCode::TokenInvalid)
    ));
    assert!(matches!(
        cache_only.verify(Audience::Ops, &other_token).await,
        Err(ErrorCode::ServiceUnavailable)
    ));

    cache
        .connect()
        .await
        .unwrap()
        .delete(&cache_key)
        .await
        .unwrap();
    clock.0.store(EPOCH + 60, Ordering::Relaxed);
    assert_eq!(user_info(&token).await.status().as_u16(), 401);
    let warmed: Option<String> = cache
        .connect()
        .await
        .unwrap()
        .get(&cache_key)
        .await
        .unwrap();
    assert_eq!(warmed.as_deref(), Some("1"));

    let offline_cache = CacheClient::open(
        "redis://127.0.0.1:1/",
        CacheKeyspace::new("test", None).unwrap(),
    )
    .unwrap();
    let durable_only = JwtConsoleTokens::new(
        jwt(),
        Arc::new(PgConsoleSessions::new(pool, clock.clone()).with_revocation_cache(offline_cache)),
    );
    assert!(matches!(
        durable_only.verify(Audience::Ops, &token).await,
        Err(ErrorCode::TokenInvalid)
    ));
    assert!(durable_only
        .verify(Audience::Ops, &other_token)
        .await
        .is_ok());

    diesel::sql_query(
        "UPDATE mp_identity.console_session SET mfa=false WHERE tenant_id=$1 AND id=$2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(other.identity.session_id)
    .execute(&mut owner)
    .unwrap();
    assert_eq!(user_info(&other_token).await.status().as_u16(), 401);
    let updated = jwt()
        .issue_access(
            Audience::Ops,
            &mp_server::services::auth::console::ConsoleIdentity {
                mfa: false,
                ..other.identity
            },
        )
        .unwrap();
    assert_eq!(user_info(&updated).await.status().as_u16(), 200);
    let other_key = format!(
        "mp:revoked:sid:{tenant}:mp-ops:{}",
        other.identity.session_id
    );
    assert_eq!(
        cache
            .connect()
            .await
            .unwrap()
            .get::<Option<String>>(&other_key)
            .await
            .unwrap(),
        None
    );
}

/// Live account and role changes restrict signed credentials that lack an MFA proof.
#[actix_web::test]
async fn restricts_existing_unverified_sessions_when_mfa_becomes_required() {
    let Fixture {
        mut owner,
        tenant,
        foreign,
        pool,
        clock,
    } = fixture();
    let sessions = PgConsoleSessions::new(pool, clock.clone());
    let config_dir = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from(
        config_dir.path(),
        &[
            ("JWT_SECRET_DEV".into(), "d".repeat(32)),
            ("JWT_SECRET_TENANT".into(), "t".repeat(32)),
            ("JWT_SECRET_OPS".into(), "o".repeat(32)),
        ]
        .into(),
    )
    .unwrap();
    let jwt = ConsoleJwt::from_config(&config.jwt.console, clock)
        .unwrap()
        .unwrap();
    let mut tokens = Vec::new();
    for (audience, tenant_id, user_id, mfa) in [
        (Audience::Tenant, tenant, 71, false),
        (Audience::Tenant, tenant, 71, true),
        (Audience::Dev, tenant, 72, false),
        (Audience::Ops, Uuid::nil(), 73, false),
    ] {
        let grant = sessions
            .issue(audience, tenant_id, user_id, mfa)
            .await
            .unwrap();
        tokens.push(jwt.issue_access(audience, &grant.identity).unwrap());
    }
    let verifier = JwtConsoleTokens::new(jwt, Arc::new(sessions));
    let restricted = |audience, token: &str| verifier.verify(audience, token);

    owner.batch_execute(&format!(
        "INSERT INTO public.casbin_rule (ptype,v0,v1,v2,app_id)
            VALUES ('g','u:71','tenant_owner','{foreign}',777);
         INSERT INTO mp_developer.developer_org (tenant_id,org_ref,name,owner_user_id,state)
            VALUES ('{tenant}','org_mfa_fixture','MFA Fixture',72,'pending');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role,state)
            SELECT id,72,'owner','active' FROM mp_developer.developer_org WHERE org_ref='org_mfa_fixture';"
    )).unwrap();
    for (audience, index, expected) in [
        (Audience::Tenant, 0, false),
        (Audience::Tenant, 1, false),
        (Audience::Dev, 2, false),
        (Audience::Ops, 3, true),
    ] {
        assert_eq!(
            restricted(audience, &tokens[index])
                .await
                .unwrap()
                .mfa_restricted,
            expected
        );
    }

    owner
        .batch_execute(&format!(
            "INSERT INTO public.casbin_rule (ptype,v0,v1,v2,app_id) VALUES
            ('g','u:71','tenant_reviewer','{tenant}',777),
            ('g','tenant_reviewer','tenant_admin','{tenant}',777);
         UPDATE mp_developer.developer_org SET state='active' WHERE org_ref='org_mfa_fixture';"
        ))
        .unwrap();
    for (audience, index, expected) in [
        (Audience::Tenant, 0, true),
        (Audience::Tenant, 1, false),
        (Audience::Dev, 2, true),
    ] {
        assert_eq!(
            restricted(audience, &tokens[index])
                .await
                .unwrap()
                .mfa_restricted,
            expected
        );
    }

    owner
        .batch_execute(&format!(
            "DELETE FROM public.casbin_rule WHERE v0='tenant_reviewer' AND v2='{tenant}';
         INSERT INTO mp_saas.tenant_settings (tenant_id, auth_policy)
           VALUES ('{tenant}', '{{\"force_mfa_roles\":[\"tenant_reviewer\"]}}');
         UPDATE mp_developer.developer_member SET state='removed' WHERE user_id=72;"
        ))
        .unwrap();
    assert!(
        restricted(Audience::Tenant, &tokens[0])
            .await
            .unwrap()
            .mfa_restricted
    );
    assert!(
        !restricted(Audience::Dev, &tokens[2])
            .await
            .unwrap()
            .mfa_restricted
    );
    owner
        .batch_execute("UPDATE public.users SET mfa_enabled=true WHERE id=72")
        .unwrap();
    assert!(
        restricted(Audience::Dev, &tokens[2])
            .await
            .unwrap()
            .mfa_restricted
    );

    let scoped = diesel::sql_query(
        "SELECT NOT has_function_privilege(
           'mp_identity_readonly', 'mp_identity.console_mfa_required(uuid,bigint)', 'EXECUTE'
         ) AND NOT has_function_privilege(
           'mp_auth_app', 'mp_identity.console_mfa_required(uuid,bigint)', 'EXECUTE'
         ) AS ok",
    )
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(scoped.ok);
}

/// An isolated set of console accounts and a database pool with the identity app role.
struct Fixture {
    owner: PgConnection,
    tenant: Uuid,
    foreign: Uuid,
    pool: DbPool,
    clock: Arc<TestClock>,
}

/// Applies migrations and creates tenant, developer, and operator accounts for a contract.
fn fixture() -> Fixture {
    let url = pg_test_db::fresh_database_url("console_refresh");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let foreign = Uuid::now_v7();
    let login = format!("console_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_console_fixture';
         GRANT mp_identity_app TO {login};
         INSERT INTO public.tenants (id,name,domain) VALUES
             ('{tenant}', 'Console', 'console.fixture.invalid'),
             ('{foreign}', 'Other', 'other.fixture.invalid'),
             ('00000000-0000-0000-0000-000000000000', 'System', 'platform.fixture.invalid')
             ON CONFLICT (id) DO NOTHING;
         INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind,locale)
           VALUES (71,'{tenant}','staff','staff@fixture.test','fixture','tenant_staff','en-US'),
                  (72,'{tenant}','dev','dev@fixture.test','fixture','developer',NULL),
                  (73,'00000000-0000-0000-0000-000000000000','ops','ops@fixture.test','fixture','operator',NULL),
                  (74,'{foreign}','other','other@fixture.test','fixture','tenant_staff',NULL),
                  (75,'00000000-0000-0000-0000-000000000000','ops2','ops2@fixture.test','fixture','operator',NULL);"
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&login).unwrap();
    restricted
        .set_password(Some("local_console_fixture"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    Fixture {
        owner,
        tenant,
        foreign,
        pool,
        clock: Arc::new(TestClock(AtomicI64::new(EPOCH))),
    }
}

/// Evicts by creation order, enforces all three limits under concurrency, and rolls back on failure.
#[actix_web::test]
async fn should_evict_oldest_session_when_ops_third_login() {
    let Fixture {
        mut owner,
        tenant,
        foreign,
        pool,
        clock,
    } = fixture();
    let sessions = PgConsoleSessions::new(pool.clone(), clock.clone());
    let other_instance = PgConsoleSessions::new(pool, clock.clone());
    let system = Uuid::nil();
    let first = sessions
        .issue(Audience::Ops, system, 73, true)
        .await
        .unwrap();
    clock.0.fetch_add(1, Ordering::Relaxed);
    let second = sessions
        .issue(Audience::Ops, system, 73, true)
        .await
        .unwrap();
    let other = sessions
        .issue(Audience::Ops, system, 75, true)
        .await
        .unwrap();
    clock.0.fetch_add(1, Ordering::Relaxed);
    let first = sessions
        .rotate(Audience::Ops, first.refresh.expose())
        .await
        .unwrap();
    clock.0.fetch_add(1, Ordering::Relaxed);
    let newest = other_instance
        .issue(Audience::Ops, system, 73, true)
        .await
        .unwrap();
    assert_eq!(
        sessions.active_locale(Audience::Ops, &first.identity).await,
        Err(ErrorCode::TokenInvalid),
        "creation time decides eviction even when the oldest session refreshed most recently",
    );
    assert!(matches!(
        other_instance
            .rotate(Audience::Ops, first.refresh.expose())
            .await,
        Err(ErrorCode::TokenInvalid)
    ));
    for grant in [&second, &newest, &other] {
        assert!(sessions
            .active_locale(Audience::Ops, &grant.identity)
            .await
            .is_ok());
    }

    owner.batch_execute(
        "CREATE FUNCTION mp_identity.fail_sign_in_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'fixture rejects new session credential'; END $$;
         CREATE TRIGGER fail_sign_in_fixture BEFORE INSERT ON mp_identity.console_refresh_token
           FOR EACH ROW EXECUTE FUNCTION mp_identity.fail_sign_in_fixture();"
    ).unwrap();
    assert!(matches!(
        other_instance.issue(Audience::Ops, system, 73, true).await,
        Err(ErrorCode::ServiceUnavailable)
    ));
    owner
        .batch_execute("DROP TRIGGER fail_sign_in_fixture ON mp_identity.console_refresh_token")
        .unwrap();
    assert!(sessions
        .active_locale(Audience::Ops, &second.identity)
        .await
        .is_ok());
    assert!(sessions
        .active_locale(Audience::Ops, &newest.identity)
        .await
        .is_ok());

    // Fill one tenant with simultaneous sign-ins and keep the other tenant's session usable.
    let foreign_staff = sessions
        .issue(Audience::Tenant, foreign, 74, false)
        .await
        .unwrap();
    for (audience, tenant, user, limit) in [
        (Audience::Dev, tenant, 72, 10),
        (Audience::Tenant, tenant, 71, 5),
        (Audience::Ops, system, 73, 2),
    ] {
        let grants = futures_util::future::try_join_all((0..limit + 3).map(|index| {
            let service = if index % 2 == 0 {
                &sessions
            } else {
                &other_instance
            };
            service.issue(audience, tenant, user, true)
        }))
        .await
        .unwrap();
        let mut live = 0;
        for grant in grants {
            match sessions.active_locale(audience, &grant.identity).await {
                Ok(_) => live += 1,
                Err(ErrorCode::TokenInvalid) => {}
                error => panic!("unexpected validation result for {audience:?}: {error:?}"),
            }
        }
        assert_eq!(live, limit, "{audience:?} concurrent sign-ins");
    }
    assert!(sessions
        .active_locale(Audience::Tenant, &foreign_staff.identity)
        .await
        .is_ok());

    // An idle-expired record keeps its expiry semantics when a new session frees no live slot.
    clock.0.store(EPOCH + 40 * 60, Ordering::Relaxed);
    let idle = sessions
        .issue(Audience::Ops, system, 73, true)
        .await
        .unwrap();
    clock.0.fetch_add(1, Ordering::Relaxed);
    let live = sessions
        .issue(Audience::Ops, system, 73, true)
        .await
        .unwrap();
    clock.0.fetch_add(30 * 60 - 1, Ordering::Relaxed);
    let fresh = sessions
        .issue(Audience::Ops, system, 73, true)
        .await
        .unwrap();
    assert!(matches!(
        sessions.rotate(Audience::Ops, idle.refresh.expose()).await,
        Err(ErrorCode::TokenExpired)
    ));
    assert!(sessions
        .active_locale(Audience::Ops, &live.identity)
        .await
        .is_ok());
    assert!(sessions
        .active_locale(Audience::Ops, &fresh.identity)
        .await
        .is_ok());
}

/// Runs issue, refresh and replay across separate transactions as the identity service role.
#[actix_web::test]
async fn should_revoke_the_console_session_on_refresh_reuse() {
    let Fixture {
        mut owner,
        tenant,
        foreign,
        pool,
        clock,
    } = fixture();
    let epoch = EPOCH;
    let sessions = PgConsoleSessions::new(pool.clone(), clock.clone());

    let first = sessions
        .issue(Audience::Tenant, tenant, 71, true)
        .await
        .unwrap();
    assert!(first.refresh.expose().starts_with("mpcr_"));
    assert_eq!(first.refresh.expose().len(), 48);
    assert!(matches!(
        sessions.issue(Audience::Tenant, foreign, 71, true).await,
        Err(ErrorCode::TokenInvalid)
    ));
    assert!(matches!(
        sessions.rotate(Audience::Dev, first.refresh.expose()).await,
        Err(ErrorCode::TokenInvalid)
    ));
    assert!(matches!(
        sessions.rotate(Audience::Tenant, "invalid").await,
        Err(ErrorCode::TokenInvalid)
    ));
    let second = sessions
        .rotate(Audience::Tenant, first.refresh.expose())
        .await
        .unwrap();
    assert_eq!(second.identity, first.identity);
    assert_ne!(second.refresh.expose(), first.refresh.expose());
    assert_eq!(
        sessions
            .active_locale(Audience::Tenant, &second.identity)
            .await
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    let config_dir = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from(
        config_dir.path(),
        &[
            ("JWT_SECRET_DEV".into(), "d".repeat(32)),
            ("JWT_SECRET_TENANT".into(), "t".repeat(32)),
            ("JWT_SECRET_OPS".into(), "o".repeat(32)),
        ]
        .into(),
    )
    .unwrap();
    let jwt = ConsoleJwt::from_config(&config.jwt.console, clock.clone())
        .unwrap()
        .unwrap();
    let bearer = jwt
        .issue_access(Audience::Tenant, &second.identity)
        .unwrap();
    let verifier = JwtConsoleTokens::new(jwt, Arc::new(sessions.clone()));
    assert_eq!(
        verifier
            .verify(Audience::Tenant, &bearer)
            .await
            .unwrap()
            .user_id,
        71
    );

    let access = diesel::sql_query(
        "SELECT NOT has_function_privilege('mp_dist_app',
                                           'mp_identity.locate_console_refresh(bytea,text)', 'EXECUTE')
           AND NOT has_function_privilege('mp_identity_readonly',
                                           'mp_identity.locate_console_refresh(bytea,text)', 'EXECUTE') AS ok",
    ).get_result::<Check>(&mut owner).unwrap();
    assert!(access.ok);
    let stored = diesel::sql_query(
        "SELECT count(*) = 2
             AND bool_and(octet_length(token_hash) = 32 AND to_jsonb(r)::text NOT LIKE '%mpcr_%')
             AND count(*) FILTER (WHERE consumed_at IS NOT NULL AND token_hash = $2) = 1
             AND count(*) FILTER (WHERE consumed_at IS NULL AND token_hash = $3) = 1 AS ok
           FROM mp_identity.console_refresh_token r WHERE session_id = $1",
    )
    .bind::<SqlUuid, _>(first.identity.session_id)
    .bind::<Binary, _>(first.refresh.hash().to_vec())
    .bind::<Binary, _>(second.refresh.hash().to_vec())
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(stored.ok);

    assert!(matches!(
        sessions
            .rotate(Audience::Tenant, first.refresh.expose())
            .await,
        Err(ErrorCode::TokenInvalid)
    ));
    let after_restart = PgConsoleSessions::new(pool.clone(), clock.clone());
    assert!(matches!(
        after_restart
            .rotate(Audience::Tenant, second.refresh.expose())
            .await,
        Err(ErrorCode::TokenInvalid)
    ));
    assert!(matches!(
        after_restart
            .active_locale(Audience::Tenant, &second.identity)
            .await,
        Err(ErrorCode::TokenInvalid)
    ));
    assert_eq!(
        verifier.verify(Audience::Tenant, &bearer).await,
        Err(ErrorCode::TokenInvalid)
    );

    let previously_live = sessions
        .issue(Audience::Tenant, tenant, 71, true)
        .await
        .unwrap();
    owner.batch_execute(
        "CREATE FUNCTION mp_identity.fail_rotation_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'fixture rejects successor token insert'; END $$;
         CREATE TRIGGER fail_rotation_fixture BEFORE INSERT ON mp_identity.console_refresh_token
           FOR EACH ROW EXECUTE FUNCTION mp_identity.fail_rotation_fixture();"
    ).unwrap();
    assert!(matches!(
        after_restart
            .rotate(Audience::Tenant, previously_live.refresh.expose())
            .await,
        Err(ErrorCode::ServiceUnavailable)
    ));
    owner
        .batch_execute("DROP TRIGGER fail_rotation_fixture ON mp_identity.console_refresh_token")
        .unwrap();
    assert!(after_restart
        .rotate(Audience::Tenant, previously_live.refresh.expose())
        .await
        .is_ok());

    let row = after_restart
        .issue(Audience::Tenant, tenant, 71, false)
        .await
        .unwrap();
    let left = after_restart.rotate(Audience::Tenant, row.refresh.expose());
    let right = after_restart.rotate(Audience::Tenant, row.refresh.expose());
    let (left, right) = tokio::join!(left, right);
    let next = match (left, right) {
        (Ok(next), Err(ErrorCode::TokenInvalid)) | (Err(ErrorCode::TokenInvalid), Ok(next)) => next,
        pair => panic!("expected exactly one rotation and one replay: {pair:?}"),
    };
    assert!(!next.identity.mfa);
    assert!(matches!(
        after_restart
            .rotate(Audience::Tenant, next.refresh.expose())
            .await,
        Err(ErrorCode::TokenInvalid)
    ));

    for (audience, tenant, user, elapsed) in [
        (Audience::Tenant, tenant, 71, 2 * 3600),
        (Audience::Dev, tenant, 72, 7 * 86_400),
        (Audience::Ops, Uuid::nil(), 73, 30 * 60),
    ] {
        clock.0.store(epoch, Ordering::Relaxed);
        let initial = after_restart
            .issue(audience, tenant, user, true)
            .await
            .unwrap();
        clock.0.store(epoch + elapsed, Ordering::Relaxed);
        assert!(matches!(
            after_restart
                .rotate(audience, initial.refresh.expose())
                .await,
            Err(ErrorCode::TokenExpired)
        ));
    }

    clock.0.store(epoch, Ordering::Relaxed);
    let mut active = after_restart
        .issue(Audience::Tenant, tenant, 71, true)
        .await
        .unwrap();
    for hour in 1..12 {
        clock.0.store(epoch + hour * 3600, Ordering::Relaxed);
        active = after_restart
            .rotate(Audience::Tenant, active.refresh.expose())
            .await
            .unwrap();
    }
    clock.0.store(epoch + 12 * 3600, Ordering::Relaxed);
    assert!(matches!(
        after_restart
            .rotate(Audience::Tenant, active.refresh.expose())
            .await,
        Err(ErrorCode::TokenExpired)
    ));
}
