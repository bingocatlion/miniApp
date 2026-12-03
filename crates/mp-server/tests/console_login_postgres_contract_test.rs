//! Console sign-in against PostgreSQL with a fixture policy.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{http::header::CACHE_CONTROL, test, App};
use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use async_trait::async_trait;
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    r2d2::{ConnectionManager, Pool},
    sql_types::{BigInt, Bool, Uuid as SqlUuid},
};
use mp_server::{
    config::AppConfig,
    errors::{ErrorCode, JsonApiError},
    middleware::RequestIdMiddleware,
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    roles::Surface as RoleSurface,
    services::auth::{
        console::{Audience, ConsoleJwt},
        console_login::{ConsoleLogin, ConsoleLoginAccount, ConsoleLoginPolicy},
    },
    surfaces::{
        self,
        console::{ConsoleTokenVerifier, JwtConsoleTokens},
        console_login::mount_login,
    },
    worker::SystemClock,
};
use serde_json::{json, Value};
use uuid::Uuid;

/// Supplies deterministic acceptance for the policy boundary in the isolated HTTP harness.
struct FixturePolicy {
    admin_url: String,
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

    async fn password_rejected(&self, _: Audience, _: &str) -> Result<(), JsonApiError> {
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
            VALUES (300,'00000000-0000-0000-0000-000000000000','ops','ops@fixture.invalid','{hash}','operator',true);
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
    let jwt = || {
        ConsoleJwt::from_config(&config.jwt.console, Arc::new(SystemClock))
            .unwrap()
            .unwrap()
    };
    let sessions = PgConsoleSessions::new(pool.clone(), Arc::new(SystemClock));
    let service = Arc::new(ConsoleLogin::new(
        pool,
        sessions.clone(),
        Arc::new(jwt()),
        Arc::new(FixturePolicy { admin_url: url }),
    ));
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
    let (_, mfa) = login("admin", "api.fixture.invalid", "ops", password, None, None).await;
    assert_eq!(mfa["code"], 1104);
    let (status, ops) = login(
        "admin",
        "api.fixture.invalid",
        "ops",
        password,
        Some("123456"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{ops}");
    assert_eq!(ops["data"]["expires_in"], 1800);
    assert_eq!(
        verifier
            .verify(Audience::Ops, ops["data"]["access_token"].as_str().unwrap())
            .await
            .unwrap()
            .user_id,
        300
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
}
