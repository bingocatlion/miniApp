//! Console enrollment using a real restricted identity role and local Redis.
#![cfg(all(feature = "diesel-backend", feature = "redis-cache"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{test, web, App, HttpResponse};
use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use async_trait::async_trait;
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    r2d2::{ConnectionManager, Pool},
};
use mp_contract::Surface;
use mp_infra::cache::{CacheClient, CacheKeyspace};
use mp_kernel::kms::{KmsEnvelope, LocalKmsEnvelope};
use mp_server::{
    config::AppConfig,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    roles::Surface as RoleSurface,
    services::auth::{
        console::{Audience, ConsoleJwt},
        console_login::{ConsoleLogin, ConsoleLoginAccount, ConsoleLoginPolicy},
        console_throttle::{ConsoleCaptchaVerifier, ConsoleSignInThrottle},
    },
    surfaces::{
        self, console::JwtConsoleTokens, console_login::mount_login,
        console_mfa_enroll::ConsoleMfaEnrollment,
    },
    worker::SystemClock,
};
use serde_json::{json, Value};
use uuid::Uuid;

/// Supplies the login fixture policy for an account with no second factor yet.
struct SetupPolicy;

#[async_trait]
impl ConsoleLoginPolicy for SetupPolicy {
    async fn before_password(
        &self,
        _: Audience,
        _: &str,
        _: Option<&str>,
    ) -> Result<(), JsonApiError> {
        Ok(())
    }

    async fn password_verified(
        &self,
        _: Audience,
        _: &str,
        _: &ConsoleLoginAccount,
        _: Option<&str>,
    ) -> Result<bool, JsonApiError> {
        Ok(false)
    }
}

#[async_trait]
impl ConsoleCaptchaVerifier for SetupPolicy {
    async fn verify(&self, _: &str) -> Result<bool, ErrorCode> {
        Ok(false)
    }
}

/// An unenrolled operator can start MFA while the ordinary console remains restricted.
#[actix_web::test]
async fn should_restrict_session_when_mfa_not_enrolled() {
    let url = pg_test_db::fresh_database_url("console_mfa_enroll");
    let mut owner = PgConnection::establish(&url).unwrap();
    let system = Uuid::nil();
    let role = format!("enroll_{}", Uuid::new_v4().simple());
    let password = "enroll-fixture-pass";
    let salt = SaltString::encode_b64(b"enroll-fixture-salt").unwrap();
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .unwrap()
        .to_string();
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'enroll_fixture';
         GRANT mp_identity_app TO {role};
         INSERT INTO tenants (id,name,domain) VALUES ('{system}','System','enroll.fixture.invalid') ON CONFLICT (id) DO NOTHING;
         INSERT INTO users (id,tenant_id,username,email,password_hash,account_kind)
            VALUES (300,'{system}','ops setup & test','ops@enroll.fixture.invalid','{hash}','operator');"
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(Some("enroll_fixture")).unwrap();
    let pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let clock = Arc::new(SystemClock);
    let sessions = PgConsoleSessions::new(pool.clone(), clock.clone());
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
    let login = Arc::new(ConsoleLogin::new(
        pool,
        sessions.clone(),
        Arc::new(jwt()),
        Arc::new(ConsoleSignInThrottle::new(
            [0x30; 32],
            clock.clone(),
            Arc::new(SetupPolicy),
        )),
        Arc::new(SetupPolicy),
    ));
    let mut chains = surfaces::SurfaceChains::offline();
    chains.console.verifier = Arc::new(JwtConsoleTokens::new(jwt(), Arc::new(sessions.clone())));
    let key_path = config_dir.path().join("fixture-kms");
    std::fs::write(&key_path, [0x52; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_path).unwrap());
    let key_ref = "mfa-enroll-fixture";
    let cache = CacheClient::open(
        &std::env::var("MP_TEST_REDIS_URL").expect("local Redis fixture"),
        CacheKeyspace::new("test", Some(&format!("mp:enroll:{}:", Uuid::new_v4()))).unwrap(),
    )
    .unwrap();
    let runtime = web::Data::new(ConsoleMfaEnrollment::new(
        sessions,
        cache.clone(),
        kms.clone(),
        key_ref.into(),
    ));
    let app = test::init_service(
        App::new()
            .app_data(runtime)
            .configure(|cfg| mount_login(cfg, login.clone()))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([RoleSurface::Console]),
                    &chains,
                    |surface, prefix, cfg| {
                        surfaces::mount_all(surface, prefix, cfg);
                        if surface == Surface::Admin {
                            cfg.route(
                                "/menu/user",
                                web::get().to(|| async { HttpResponse::Ok().finish() }),
                            );
                        }
                    },
                )
            }),
    )
    .await;
    let signed_in = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/login")
            .set_json(json!({"username": "ops setup & test", "password": password}))
            .to_request(),
    )
    .await;
    assert_eq!(signed_in.status().as_u16(), 200);
    let signed_in: Value = test::read_body_json(signed_in).await;
    let token = signed_in["data"]["access_token"].as_str().unwrap();
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::HS256);
    validation.set_audience(&[Audience::Ops.as_str()]);
    let claims = jsonwebtoken::decode::<Value>(
        token,
        &jsonwebtoken::DecodingKey::from_secret("o".repeat(32).as_bytes()),
        &validation,
    )
    .unwrap()
    .claims;
    let header = ("Authorization", format!("Bearer {token}"));
    let denied = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/admin/menu/user")
            .insert_header(header.clone())
            .to_request(),
    )
    .await;
    assert_eq!(denied.status().as_u16(), 403);
    assert_eq!(test::read_body_json::<Value, _>(denied).await["code"], 1103);
    let enrolled = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/mfa:enroll")
            .insert_header(header)
            .set_json(json!({}))
            .to_request(),
    )
    .await;
    assert_eq!(enrolled.status().as_u16(), 200);
    assert_eq!(enrolled.headers().get("Cache-Control").unwrap(), "no-store");
    let body = test::read_body_json::<Value, _>(enrolled).await;
    let data = &body["data"];
    let challenge: Uuid = serde_json::from_value(data["challenge_id"].clone()).unwrap();
    assert_eq!(data["expires_in"], 600);
    let uri = reqwest::Url::parse(data["otpauth_uri"].as_str().unwrap()).unwrap();
    assert_eq!(uri.scheme(), "otpauth");
    assert_eq!(uri.host_str(), Some("totp"));
    assert_eq!(uri.path(), "/Owl:ops%20setup%20%26%20test");
    let params: std::collections::HashMap<_, _> = uri.query_pairs().collect();
    assert_eq!(params["issuer"], "Owl");
    let secret = &params["secret"];
    assert_eq!(secret.len(), 32);
    let codes = data["recovery_codes"].as_array().unwrap();
    assert_eq!(codes.len(), 10);
    assert_eq!(
        codes
            .iter()
            .map(|code| code.as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        10
    );

    let sid = claims["sid"].as_str().unwrap();
    let key = format!("mp:mfa:enroll:300:{system}:{sid}");
    let pending: String = cache.connect().await.unwrap().get(&key).await.unwrap();
    assert!(!pending.contains(secret.as_ref() as &str));
    assert!(codes
        .iter()
        .all(|code| !pending.contains(code.as_str().unwrap())));
    let pending: Value = serde_json::from_str(&pending).unwrap();
    assert_eq!(pending["challenge_id"], challenge.to_string());
    let sealed: Vec<u8> = serde_json::from_value(pending["secret_enc"].clone()).unwrap();
    assert_eq!(kms.unwrap(key_ref, &sealed).await.unwrap().len(), 20);
    for (code, hash) in codes
        .iter()
        .zip(pending["recovery_hashes"].as_array().unwrap())
    {
        let hash = PasswordHash::new(hash.as_str().unwrap()).unwrap();
        assert_eq!(hash.algorithm.as_str(), "argon2id");
        Argon2::default()
            .verify_password(code.as_str().unwrap().as_bytes(), &hash)
            .unwrap();
    }

    let still_denied = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/admin/menu/user")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    assert_eq!(still_denied.status().as_u16(), 403);
    owner
        .batch_execute("UPDATE public.users SET mfa_enabled=true WHERE id=300")
        .unwrap();
    let already_enrolled = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/mfa:enroll")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({}))
            .to_request(),
    )
    .await;
    assert_eq!(already_enrolled.status().as_u16(), 403);
    assert_eq!(
        test::read_body_json::<Value, _>(already_enrolled).await["code"],
        1103
    );
}
