//! Console sign-in against PostgreSQL with a fixture policy.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{http::header::CACHE_CONTROL, test, App};
use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    r2d2::{ConnectionManager, Pool},
    sql_types::{BigInt, Binary, Bool, Uuid as SqlUuid},
};
use mp_kernel::kms::{KmsEnvelope, LocalKmsEnvelope};
use mp_server::{
    config::AppConfig,
    errors::{ErrorCode, JsonApiError},
    middleware::RequestIdMiddleware,
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    roles::Surface as RoleSurface,
    services::auth::{
        console::{Audience, ConsoleJwt},
        console_login::{ConsoleLogin, ConsoleLoginAccount, ConsoleLoginPolicy},
        console_throttle::{ConsoleCaptchaVerifier, ConsoleSignInThrottle},
    },
    surfaces::{
        self,
        console::{ConsoleTokenVerifier, JwtConsoleTokens},
        console_login::mount_login,
    },
    worker::Clock,
};
use serde_json::{json, Value};
use uuid::Uuid;

/// A clock that can move directly to either side of a throttle deadline.
struct TestClock(std::sync::atomic::AtomicI64);

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(self.0.load(std::sync::atomic::Ordering::Relaxed), 0).unwrap()
    }
}

/// Supplies deterministic acceptance for the policy boundary in the isolated HTTP harness.
struct FixturePolicy {
    admin_url: String,
}

/// Accepts only the fixture CAPTCHA response.
struct FixtureCaptcha;

#[async_trait]
impl ConsoleCaptchaVerifier for FixtureCaptcha {
    async fn verify(&self, response: &str) -> Result<bool, ErrorCode> {
        Ok(response == "fixture-valid")
    }
}

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

#[async_trait]
impl ConsoleLoginPolicy for FixturePolicy {
    async fn before_password(
        &self,
        _: Audience,
        _: &str,
        captcha: Option<&str>,
    ) -> Result<(), JsonApiError> {
        if captcha == Some("fixture-reject") {
            return Err(JsonApiError::new(ErrorCode::AuthFailed));
        }
        Ok(())
    }

    async fn password_verified(
        &self,
        audience: Audience,
        _: &str,
        account: &ConsoleLoginAccount,
        totp: Option<&str>,
    ) -> Result<bool, JsonApiError> {
        if totp == Some("fixture-rotate-password") {
            let url = self.admin_url.clone();
            let tenant = account.tenant_id;
            let user_id = account.user_id;
            actix_web::web::block(move || {
                let mut conn = PgConnection::establish(&url).unwrap();
                diesel::sql_query(
                    "UPDATE public.users SET password_hash = 'changed by fixture'
                     WHERE tenant_id = $1 AND id = $2",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(user_id)
                .execute(&mut conn)
                .unwrap();
            })
            .await
            .unwrap();
        }
        if audience == Audience::Ops && account.mfa_enabled && totp != Some("123456") {
            return Err(JsonApiError::new(ErrorCode::MfaRequired));
        }
        Ok(totp.is_some())
    }
}

/// Exercises the real catalog routes and session authority with a restricted database login.
#[actix_web::test]
async fn it_console_login() {
    let url = pg_test_db::fresh_database_url("console_login");
    let mut owner = PgConnection::establish(&url).unwrap();
    let grants = diesel::sql_query(
        "SELECT has_function_privilege('mp_identity_app','mp_identity.locate_console_account(text,text,text)','EXECUTE')
                AND NOT has_function_privilege('mp_identity_readonly','mp_identity.locate_console_account(text,text,text)','EXECUTE')
                AND NOT has_function_privilege('mp_auth_app','mp_identity.locate_console_account(text,text,text)','EXECUTE') AS ok",
    ).get_result::<Check>(&mut owner).unwrap();
    assert!(grants.ok);
    let role = format!("console_login_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_login_fixture';
         GRANT mp_identity_app TO {role};"
        ))
        .unwrap();
    let password = "console-fixture-password";
    let hash = Argon2::default()
        .hash_password(
            password.as_bytes(),
            &SaltString::encode_b64(b"login-fixture-salt").unwrap(),
        )
        .unwrap()
        .to_string();
    let mut active_tenant = Uuid::nil();
    for (index, status) in ["active", "suspended", "pending", "tombstoned", "active"]
        .into_iter()
        .enumerate()
    {
        let tenant = Uuid::now_v7();
        if index == 0 {
            active_tenant = tenant;
        }
        owner.batch_execute(&format!(
            "INSERT INTO public.tenants (id, name, domain, state)
               VALUES ('{tenant}','Fixture {index}','tenant-{index}.fixture.invalid','{status}');
             INSERT INTO mp_saas.tenant_domain (tenant_id,kind,domain,state,verify_token)
               VALUES ('{tenant}','console','console-{index}.fixture.invalid','active','fixture'),
                      ('{tenant}','auth_issuer','issuer-{index}.fixture.invalid','active','fixture');
             INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind)
               VALUES ({},'{tenant}','staff','staff@{index}.fixture.invalid','{hash}','tenant_staff'),
                      ({},'{tenant}','dev','dev@{index}.fixture.invalid','{hash}','developer');",
            100 + index, 200 + index,
        )).unwrap();
        if index == 4 {
            owner.batch_execute(&format!(
                "UPDATE public.users SET email='DEV@0.fixture.invalid' WHERE tenant_id='{tenant}' AND id=204"
            )).unwrap();
        }
    }
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('00000000-0000-0000-0000-000000000000','System','system.fixture.invalid')
           ON CONFLICT (id) DO NOTHING;
         INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind,mfa_enabled)
            VALUES (300,'00000000-0000-0000-0000-000000000000','ops','ops@fixture.invalid','{hash}','operator',true),
                   (302,'00000000-0000-0000-0000-000000000000','ops-setup','setup@fixture.invalid','{hash}','operator',false);
         INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind,is_active)
            VALUES (301,'{active_tenant}','disabled','disabled@fixture.invalid','{hash}','tenant_staff',false);"
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted
        .set_password(Some("local_login_fixture"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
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
    let now = 1_900_000_000;
    let clock = Arc::new(TestClock(std::sync::atomic::AtomicI64::new(now)));
    let jwt = || {
        ConsoleJwt::from_config(&config.jwt.console, clock.clone())
            .unwrap()
            .unwrap()
    };
    let sessions = PgConsoleSessions::new(pool.clone(), clock.clone());
    let key_path = directory.path().join("test-wrapping-key");
    std::fs::write(&key_path, [0x41; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_path).unwrap());
    let key_ref = "console-totp-fixture";
    let sealed = kms.wrap(key_ref, b"12345678901234567890").await.unwrap();
    let recovery_code = "ABCDEFGHIJKLMNOPQRSTUVWXYA";
    let recovery_hash = Argon2::default()
        .hash_password(
            recovery_code.as_bytes(),
            &SaltString::encode_b64(b"fixture-recovery-code").unwrap(),
        )
        .unwrap()
        .to_string();
    diesel::sql_query("UPDATE public.users SET mfa_secret_enc = $1, mfa_recovery_hashes = ARRAY[$2] WHERE id = 300")
        .bind::<Binary, _>(sealed)
        .bind::<diesel::sql_types::Text, _>(recovery_hash)
        .execute(&mut owner)
        .unwrap();
    let service = Arc::new(
        ConsoleLogin::new(
            pool,
            sessions.clone(),
            Arc::new(jwt()),
            Arc::new(ConsoleSignInThrottle::new(
                [0x19; 32],
                clock.clone(),
                Arc::new(FixtureCaptcha),
            )),
            Arc::new(FixturePolicy { admin_url: url }),
        )
        .with_totp(kms, key_ref.into()),
    );
    let verifier = JwtConsoleTokens::new(jwt(), Arc::new(sessions));
    let app = test::init_service(
        App::new()
            .wrap(RequestIdMiddleware)
            .configure(mp_server::api::configure)
            .configure(|cfg| mount_login(cfg, service.clone()))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([RoleSurface::Console]),
                    &surfaces::SurfaceChains::offline(),
                    surfaces::mount_all,
                )
            }),
    )
    .await;
    let request_id = Uuid::now_v7().to_string();
    let login = |surface: &str,
                 host: &str,
                 username: &str,
                 password: &str,
                 totp: Option<&str>,
                 captcha: Option<&str>| {
        let request = test::TestRequest::post()
            .uri(&format!("/api/v1/{surface}/auth/login"))
            .insert_header(("Host", host))
            .insert_header(("X-Request-Id", request_id.as_str()))
            .insert_header(("X-Forwarded-Host", "console-0.fixture.invalid"))
            .set_json(json!({"username": username, "password": password, "totp": totp, "captcha": captcha}))
            .to_request();
        async {
            let response = test::call_service(&app, request).await;
            assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-store");
            let status = response.status().as_u16();
            (status, test::read_body_json::<Value, _>(response).await)
        }
    };

    let (status, success) = login(
        "dev",
        "api.fixture.invalid",
        " DEV@2.fixture.invalid ",
        password,
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{success}");
    let data = &success["data"];
    assert_eq!(data["expires_in"], 3600);
    assert!(data["user"].as_str().unwrap().starts_with("mp_usr_"));
    assert!(data["refresh_token"].as_str().unwrap().starts_with("mpcr_"));
    assert_eq!(
        verifier
            .verify(Audience::Dev, data["access_token"].as_str().unwrap())
            .await
            .unwrap()
            .user_id,
        202
    );

    let (status, failure) = login(
        "dev",
        "api.fixture.invalid",
        "dev@2.fixture.invalid",
        "wrong",
        None,
        None,
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(failure["code"], 1100);
    for email in [
        "unknown@fixture.invalid",
        "ops@fixture.invalid",
        "dev@0.fixture.invalid",
    ] {
        assert_eq!(
            login("dev", "api.fixture.invalid", email, password, None, None).await,
            (401, failure.clone())
        );
    }
    for host in [
        "issuer-0.fixture.invalid",
        "unknown.fixture.invalid",
        "console-0.fixture.invalid:9999",
    ] {
        assert_eq!(
            login("tenant", host, "staff", password, None, None).await,
            (401, failure.clone())
        );
    }
    assert_eq!(
        login(
            "tenant",
            "console-0.fixture.invalid",
            "disabled",
            "wrong",
            None,
            None
        )
        .await,
        (401, failure.clone())
    );
    assert_eq!(
        login(
            "tenant",
            "console-0.fixture.invalid",
            "staff",
            password,
            None,
            Some("fixture-reject")
        )
        .await,
        (401, failure)
    );
    for (host, user, code) in [
        ("console-0.fixture.invalid", "disabled", 1200),
        ("console-1.fixture.invalid", "staff", 1301),
        ("console-2.fixture.invalid", "staff", 1303),
        ("console-3.fixture.invalid", "staff", 1300),
    ] {
        let (_, error) = login("tenant", host, user, password, None, None).await;
        assert_eq!(error["code"], code, "{host}: {error}");
    }
    let (status, staff) = login(
        "tenant",
        "CONSOLE-0.fixture.invalid:443",
        "staff",
        password,
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{staff}");
    let principal = verifier
        .verify(
            Audience::Tenant,
            staff["data"]["access_token"].as_str().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        (principal.user_id, principal.tenant_id),
        (100, active_tenant)
    );
    let (status, denied) = login("admin", "api.fixture.invalid", "ops", "wrong", None, None).await;
    assert_eq!((status, denied["code"].as_i64()), (401, Some(1100)));
    assert!(denied["details"]["challenge_id"].is_null());
    let ((status, mfa), (_, concurrent)) = futures_util::future::join(
        login("admin", "api.fixture.invalid", "ops", password, None, None),
        login("admin", "api.fixture.invalid", "ops", password, None, None),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(mfa["code"], 1104);
    let challenge: Uuid = serde_json::from_value(mfa["details"]["challenge_id"].clone()).unwrap();
    assert_eq!(concurrent["details"]["challenge_id"], challenge.to_string());
    let pending = diesel::sql_query(
        "SELECT EXISTS (
            SELECT 1 FROM mp_auth.mfa_challenge WHERE id = $1 AND subject_kind = 'console'
             AND subject_id = '300' AND method = 'totp' AND verified_at IS NULL AND attempts = 0
             AND console_audience = 'mp-ops' AND console_tenant_id = '00000000-0000-0000-0000-000000000000'
             AND expires_at - created_at = interval '5 minutes'
         ) AND NOT EXISTS (
            SELECT 1 FROM mp_identity.console_session WHERE user_id = 300
         ) AND NOT has_function_privilege(
            'mp_auth_app', 'mp_identity.start_console_mfa_challenge(uuid,bigint,text,timestamptz)', 'EXECUTE'
         ) AS ok",
    )
    .bind::<SqlUuid, _>(challenge)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(pending.ok);

    clock
        .0
        .store(now + 299, std::sync::atomic::Ordering::Relaxed);
    let (_, mfa) = login("admin", "api.fixture.invalid", "ops", password, None, None).await;
    assert_eq!(mfa["details"]["challenge_id"], challenge.to_string());
    clock
        .0
        .store(now + 300, std::sync::atomic::Ordering::Relaxed);
    let (_, mfa) = login("admin", "api.fixture.invalid", "ops", password, None, None).await;
    assert_eq!(mfa["code"], 1104);
    let renewed: Uuid = serde_json::from_value(mfa["details"]["challenge_id"].clone()).unwrap();
    assert_ne!(renewed, challenge);
    for _ in 0..5 {
        let (status, wrong) = login(
            "admin",
            "api.fixture.invalid",
            "ops",
            password,
            Some("000000"),
            None,
        )
        .await;
        assert_eq!((status, wrong["code"].as_i64()), (401, Some(1104)));
        assert_eq!(wrong["details"]["challenge_id"], renewed.to_string());
    }
    let (status, burned) = login(
        "admin",
        "api.fixture.invalid",
        "ops",
        password,
        Some("944534"),
        None,
    )
    .await;
    assert_eq!((status, burned["code"].as_i64()), (401, Some(1104)));
    let persisted = diesel::sql_query(
        "SELECT attempts = 5 AND verified_at IS NULL AS ok FROM mp_auth.mfa_challenge WHERE id = $1",
    )
    .bind::<SqlUuid, _>(renewed)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(persisted.ok);
    clock
        .0
        .store(now + 600, std::sync::atomic::Ordering::Relaxed);

    let valid_totp = || {
        login(
            "admin",
            "api.fixture.invalid",
            "ops",
            password,
            Some("809416"),
            None,
        )
    };
    owner
        .batch_execute(
            "CREATE FUNCTION public.reject_totp_session() RETURNS trigger LANGUAGE plpgsql AS $$
                BEGIN RAISE EXCEPTION 'fixture rejects this session'; END;
             $$;
             CREATE TRIGGER reject_totp_session BEFORE INSERT ON mp_identity.console_session
               FOR EACH ROW WHEN (NEW.user_id = 300) EXECUTE FUNCTION public.reject_totp_session();",
        )
        .unwrap();
    let (status, rejected) = valid_totp().await;
    assert_eq!((status, rejected["code"].as_i64()), (503, Some(1003)));
    owner
        .batch_execute("DROP TRIGGER reject_totp_session ON mp_identity.console_session;")
        .unwrap();
    let (first, second) = futures_util::future::join(valid_totp(), valid_totp()).await;
    let ((status, ops), (replay_status, replay)) = if first.0 == 200 {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(status, 200, "{ops}");
    assert_eq!((replay_status, replay["code"].as_i64()), (401, Some(1104)));
    assert_eq!(ops["data"]["expires_in"], 1800);
    assert_eq!(
        verifier
            .verify(Audience::Ops, ops["data"]["access_token"].as_str().unwrap())
            .await
            .unwrap()
            .user_id,
        300
    );
    let (status, replay) = valid_totp().await;
    assert_eq!((status, replay["code"].as_i64()), (401, Some(1104)));
    let recovery_challenge: Uuid =
        serde_json::from_value(replay["details"]["challenge_id"].clone()).unwrap();
    let verify_factor_at = |surface: &str, host: &str, body: Value| {
        let request = test::TestRequest::post()
            .uri(&format!("/api/v1/{surface}/auth/mfa:verify"))
            .insert_header(("Host", host))
            .insert_header(("X-Forwarded-Host", "console-0.fixture.invalid"))
            .set_json(body)
            .to_request();
        async {
            let response = test::call_service(&app, request).await;
            let status = response.status().as_u16();
            let payload = test::read_body_json::<Value, _>(response).await;
            (status, payload)
        }
    };
    let verify_factor =
        |surface: &str, body: Value| verify_factor_at(surface, "api.fixture.invalid", body);
    let recover = || {
        verify_factor(
            "admin",
            json!({
                "challenge_id": recovery_challenge,
                "recovery_code": recovery_code,
            }),
        )
    };
    owner
        .batch_execute(
            "CREATE TRIGGER reject_recovery_session BEFORE INSERT ON mp_identity.console_session
           FOR EACH ROW WHEN (NEW.user_id = 300) EXECUTE FUNCTION public.reject_totp_session();",
        )
        .unwrap();
    let (status, rejected) = recover().await;
    assert_eq!((status, rejected["code"].as_i64()), (503, Some(1003)));
    owner
        .batch_execute("DROP TRIGGER reject_recovery_session ON mp_identity.console_session;")
        .unwrap();
    let (first, second) = futures_util::future::join(recover(), recover()).await;
    let ((status, recovered), (repeat_status, _)) = if first.0 == 200 {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(status, 200, "{recovered}");
    assert_eq!(repeat_status, 401);
    assert!(
        !verifier
            .verify(
                Audience::Ops,
                recovered["data"]["access_token"].as_str().unwrap()
            )
            .await
            .unwrap()
            .mfa_restricted
    );
    let (_, new_challenge) =
        login("admin", "api.fixture.invalid", "ops", password, None, None).await;
    let new_challenge = new_challenge["details"]["challenge_id"].clone();
    assert_ne!(new_challenge, recovery_challenge.to_string());
    let (status, repeated_code) = verify_factor(
        "admin",
        json!({
            "challenge_id": new_challenge,
            "recovery_code": recovery_code,
        }),
    )
    .await;
    assert_eq!((status, repeated_code["code"].as_i64()), (401, Some(1104)));
    let remaining = diesel::sql_query(
        "SELECT cardinality(mfa_recovery_hashes) = 0 AS ok FROM public.users WHERE id=300",
    )
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(remaining.ok);
    clock
        .0
        .store(now + 630, std::sync::atomic::Ordering::Relaxed);
    let (status, wrong_surface) = verify_factor(
        "dev",
        json!({
            "challenge_id": new_challenge, "totp": "415348",
        }),
    )
    .await;
    assert_eq!((status, wrong_surface["code"].as_i64()), (401, Some(1104)));
    let (status, totp_verified) = verify_factor(
        "admin",
        json!({
            "challenge_id": new_challenge, "totp": "415348",
        }),
    )
    .await;
    assert_eq!(status, 200, "{totp_verified}");
    let (_, pending_before_change) =
        login("admin", "api.fixture.invalid", "ops", password, None, None).await;
    let stale_challenge = pending_before_change["details"]["challenge_id"].clone();
    assert!(stale_challenge.is_string());
    owner
        .batch_execute(
            "UPDATE public.users SET password_hash='changed after challenge' WHERE id=300",
        )
        .unwrap();
    clock
        .0
        .store(now + 660, std::sync::atomic::Ordering::Relaxed);
    let (status, stale_factor) = verify_factor(
        "admin",
        json!({"challenge_id": stale_challenge, "totp": "800287"}),
    )
    .await;
    assert_eq!((status, stale_factor["code"].as_i64()), (401, Some(1104)));
    let (status, setup) = login(
        "admin",
        "api.fixture.invalid",
        "ops-setup",
        password,
        Some("123456"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{setup}");
    assert!(
        verifier
            .verify(
                Audience::Ops,
                setup["data"]["access_token"].as_str().unwrap()
            )
            .await
            .unwrap()
            .mfa_restricted
    );

    let (status, stale_password) = login(
        "tenant",
        "console-0.fixture.invalid",
        "staff",
        password,
        Some("fixture-rotate-password"),
        None,
    )
    .await;
    assert_eq!(status, 401, "{stale_password}");
    assert_eq!(stale_password["code"], 1100);
    let stale_session = diesel::sql_query(
        "SELECT count(*) = 1 AS ok FROM mp_identity.console_session WHERE tenant_id = $1 AND user_id = 100",
    )
    .bind::<SqlUuid, _>(active_tenant)
    .get_result::<Check>(&mut owner).unwrap();
    assert!(stale_session.ok);

    diesel::sql_query(
        "UPDATE public.users SET password_hash=$1, mfa_enabled=true,
             mfa_secret_enc=(SELECT mfa_secret_enc FROM public.users WHERE id=300) WHERE id=100",
    )
    .bind::<diesel::sql_types::Text, _>(&hash)
    .execute(&mut owner)
    .unwrap();
    let (status, tenant_challenge) = login(
        "tenant",
        "console-0.fixture.invalid",
        "staff",
        password,
        None,
        None,
    )
    .await;
    assert_eq!(
        (status, tenant_challenge["code"].as_i64()),
        (401, Some(1104))
    );
    let tenant_code = json!({
        "challenge_id": tenant_challenge["details"]["challenge_id"],
        "totp": "800287",
    });
    let (status, wrong_host) =
        verify_factor_at("tenant", "console-1.fixture.invalid", tenant_code.clone()).await;
    assert_eq!((status, wrong_host["code"].as_i64()), (401, Some(1104)));
    let (status, verified_tenant) =
        verify_factor_at("tenant", "console-0.fixture.invalid", tenant_code).await;
    assert_eq!(status, 200, "{verified_tenant}");
}

/// Verifies the shared threshold, correct-password denial, expiry, and success reset.
#[actix_web::test]
async fn should_lock_15_minutes_after_10_failures() {
    use std::sync::atomic::{AtomicI64, Ordering};

    let url = pg_test_db::fresh_database_url("console_throttle");
    let mut owner = PgConnection::establish(&url).unwrap();
    let role = format!("throttle_{}", Uuid::new_v4().simple());
    let tenant = Uuid::now_v7();
    let password = "fixture-valid-password";
    let hash = Argon2::default()
        .hash_password(
            password.as_bytes(),
            &SaltString::encode_b64(b"throttle-fixture").unwrap(),
        )
        .unwrap()
        .to_string();
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_console_fixture';
         GRANT mp_identity_app TO {role};
         INSERT INTO public.tenants (id,name,domain) VALUES
           ('{tenant}','Throttle','throttle.fixture.invalid'),
           ('00000000-0000-0000-0000-000000000000','System','platform.fixture.invalid')
           ON CONFLICT (id) DO NOTHING;
         INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind)
           VALUES (121,'{tenant}','fixture','rate@fixture.invalid','{hash}','developer'),
                  (122,'00000000-0000-0000-0000-000000000000','rate@fixture.invalid','ops@fixture.invalid','{hash}','operator');"
    )).unwrap();

    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted
        .set_password(Some("local_console_fixture"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let config = AppConfig::load_from(
        keys.path(),
        &[
            ("JWT_SECRET_DEV".into(), "d".repeat(32)),
            ("JWT_SECRET_TENANT".into(), "t".repeat(32)),
            ("JWT_SECRET_OPS".into(), "o".repeat(32)),
        ]
        .into(),
    )
    .unwrap();
    let now = 1_900_000_000;
    let clock = Arc::new(TestClock(AtomicI64::new(now)));
    let jwt = Arc::new(
        ConsoleJwt::from_config(&config.jwt.console, clock.clone())
            .unwrap()
            .unwrap(),
    );
    let sessions = PgConsoleSessions::new(pool.clone(), clock.clone());
    let service = || {
        Arc::new(ConsoleLogin::new(
            pool.clone(),
            sessions.clone(),
            jwt.clone(),
            Arc::new(ConsoleSignInThrottle::new(
                [0x19; 32],
                clock.clone(),
                Arc::new(FixtureCaptcha),
            )),
            Arc::new(FixturePolicy {
                admin_url: url.clone(),
            }),
        ))
    };
    let first = test::init_service(App::new().configure(|cfg| mount_login(cfg, service()))).await;
    let second = test::init_service(App::new().configure(|cfg| mount_login(cfg, service()))).await;
    let request = |surface: &str, login: &str, pass: &str, captcha: Option<&str>| {
        test::TestRequest::post()
            .uri(&format!("/api/v1/{surface}/auth/login"))
            .set_json(json!({"username":login,"password":pass,"captcha":captcha}))
            .to_request()
    };
    let login = "rate@fixture.invalid";
    for _ in 0..5 {
        let rejected: Value =
            test::call_and_read_body_json(&first, request("dev", login, "wrong", None)).await;
        assert_eq!(rejected["code"], 1100);
    }
    let sixth: Value = test::call_and_read_body_json(
        &second,
        request("dev", " RATE@FIXTURE.INVALID ", password, None),
    )
    .await;
    assert_eq!(sixth["code"], 1100, "the sixth attempt requires a CAPTCHA");
    let invalid: Value =
        test::call_and_read_body_json(&second, request("dev", login, password, Some("invalid")))
            .await;
    assert_eq!(invalid["code"], 1100);
    for _ in 5..10 {
        let rejected: Value = test::call_and_read_body_json(
            &second,
            request("dev", login, "wrong", Some("fixture-valid")),
        )
        .await;
        assert_eq!(rejected["code"], 1100);
    }
    let locked = diesel::sql_query(
        "SELECT count(*) = 1 AND bool_and(failures = 10 AND locked_until = to_timestamp(1900000900)) AS ok
         FROM mp_auth.sign_in_throttle WHERE subject LIKE 'console:mp-dev:%'",
    ).get_result::<Check>(&mut owner).unwrap();
    assert!(locked.ok);

    clock.0.store(now + 899, Ordering::Relaxed);
    let rejected: Value = test::call_and_read_body_json(
        &first,
        request("dev", login, password, Some("fixture-valid")),
    )
    .await;
    assert_eq!(
        rejected["code"], 1100,
        "the correct password cannot skip the lock"
    );
    let ops: Value =
        test::call_and_read_body_json(&second, request("admin", login, password, None)).await;
    assert_eq!(
        ops["code"], 0,
        "the same username on another audience has an independent budget"
    );
    clock.0.store(now + 900, Ordering::Relaxed);
    let unlocked: Value =
        test::call_and_read_body_json(&second, request("dev", login, password, None)).await;
    assert_eq!(unlocked["code"], 0);
    for _ in 0..4 {
        let rejected: Value =
            test::call_and_read_body_json(&first, request("dev", login, "wrong", None)).await;
        assert_eq!(rejected["code"], 1100);
    }
    owner.batch_execute(
        "CREATE FUNCTION mp_identity.reject_throttle_issue_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'fixture rejects session issuance'; END $$;
         CREATE TRIGGER reject_throttle_issue_fixture BEFORE INSERT ON mp_identity.console_refresh_token
             FOR EACH ROW EXECUTE FUNCTION mp_identity.reject_throttle_issue_fixture();"
    ).unwrap();
    let failed: Value =
        test::call_and_read_body_json(&second, request("dev", login, password, None)).await;
    assert_eq!(failed["code"], ErrorCode::ServiceUnavailable.code());
    let retained = diesel::sql_query(
        "SELECT count(*) = 1 AND bool_and(failures = 4) AS ok
         FROM mp_auth.sign_in_throttle WHERE subject LIKE 'console:mp-dev:%'",
    )
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(retained.ok);
    owner
        .batch_execute(
            "DROP TRIGGER reject_throttle_issue_fixture ON mp_identity.console_refresh_token",
        )
        .unwrap();
    let cleared: Value =
        test::call_and_read_body_json(&second, request("dev", login, password, None)).await;
    assert_eq!(cleared["code"], 0);
    let attempts = diesel::sql_query(
        "SELECT NOT EXISTS(SELECT 1 FROM mp_auth.sign_in_throttle WHERE subject LIKE 'console:mp-dev:%') AS ok",
    ).get_result::<Check>(&mut owner).unwrap();
    assert!(attempts.ok);

    let burst = futures_util::future::join_all((0..8).map(|i| {
        let app = if i % 2 == 0 { &first } else { &second };
        test::call_and_read_body_json::<_, _, Value>(app, request("dev", login, "wrong", None))
    }))
    .await;
    assert!(burst.iter().all(|response| response["code"] == 1100));
    let concurrent = diesel::sql_query(
        "SELECT count(*) = 1 AND bool_and(failures = 5 AND locked_until IS NULL
                                      AND subject ~ '^console:mp-dev:[0-9a-f]{64}$') AS ok
         FROM mp_auth.sign_in_throttle WHERE subject LIKE 'console:mp-dev:%'",
    )
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(
        concurrent.ok,
        "the unchallenged burst verifies exactly five passwords"
    );
    let privileges = diesel::sql_query(
        "SELECT NOT has_schema_privilege('mp_identity_app', 'mp_auth', 'USAGE')
            AND NOT has_table_privilege('mp_identity_app', 'mp_auth.sign_in_throttle', 'SELECT')
            AND NOT has_function_privilege('mp_dist_app', 'mp_identity.read_console_sign_in_throttle(text)', 'EXECUTE') AS ok",
    ).get_result::<Check>(&mut owner).unwrap();
    assert!(privileges.ok);
    owner
        .batch_execute(
            "INSERT INTO mp_auth.sign_in_throttle (subject,failures) VALUES ('native:fixture',3)",
        )
        .unwrap();
    let error = pool
        .get()
        .unwrap()
        .batch_execute(
            "SELECT mp_identity.write_console_sign_in_throttle('native:fixture',now(),true)",
        )
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("invalid console throttle subject"));
    let untouched = diesel::sql_query(
        "SELECT EXISTS(SELECT 1 FROM mp_auth.sign_in_throttle WHERE subject='native:fixture' AND failures=3) AS ok",
    ).get_result::<Check>(&mut owner).unwrap();
    assert!(untouched.ok);
}
