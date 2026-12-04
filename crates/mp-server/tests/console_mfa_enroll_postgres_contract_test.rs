//! Console enrollment using a real restricted identity role and local Redis.
#![cfg(all(feature = "diesel-backend", feature = "redis-cache"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
};

use actix_web::{test, web, App, HttpResponse};
use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    r2d2::{ConnectionManager, Pool},
};
use hmac::{Hmac, Mac};
use mp_contract::Surface;
use mp_infra::cache::{CacheClient, CacheKeyspace};
use mp_kernel::kms::{KmsEnvelope, LocalKmsEnvelope};
use mp_server::{
    config::AppConfig,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::console_sessions::PgConsoleSessions,
    roles::Surface as RoleSurface,
    services::auth::{
        console::{AccountKind, Audience, ConsoleIdentity, ConsoleJwt},
        console_login::{ConsoleLogin, ConsoleLoginAccount, ConsoleLoginPolicy},
        console_throttle::{ConsoleCaptchaVerifier, ConsoleSignInThrottle},
    },
    surfaces::{
        self, console::JwtConsoleTokens, console_login::mount_login,
        console_mfa_enroll::ConsoleMfaEnrollment,
    },
    worker::Clock,
};
use serde_json::{json, Value};
use sha1::Sha1;
use uuid::Uuid;

/// Deterministic clock for TOTP and enrollment deadlines.
struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(self.0.load(Ordering::Relaxed), 0).unwrap()
    }
}

/// A missing proof opens one fixed verification window for the verified console session.
#[actix_web::test]
async fn should_reuse_step_up_challenge_without_consuming_business_key() {
    let url = pg_test_db::fresh_database_url("console_step_up");
    let mut owner = PgConnection::establish(&url).unwrap();
    let system = Uuid::nil();
    let session = Uuid::now_v7();
    let public_id = Uuid::now_v7();
    let role = format!("step_up_{}", Uuid::new_v4().simple());
    let epoch = 1_900_000_000;
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'step_up_fixture';
         GRANT mp_identity_app TO {role};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{system}','System','step-up.fixture.invalid')
            ON CONFLICT (id) DO NOTHING;
         INSERT INTO public.users
             (id,tenant_id,public_id,username,email,password_hash,account_kind,mfa_enabled,mfa_secret_enc)
             VALUES (330,'{system}','{public_id}','operator','step-up@fixture.invalid','fixture','operator',true,decode('00','hex'));
         INSERT INTO mp_identity.console_session
             (tenant_id,id,user_id,audience,mfa,created_at,last_seen_at,expires_at)
             VALUES ('{system}','{session}',330,'mp-ops',true,to_timestamp({epoch}),to_timestamp({epoch}),to_timestamp({epoch}+3600));"
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(Some("step_up_fixture")).unwrap();
    let pool = Pool::builder()
        .max_size(3)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let clock = Arc::new(TestClock(AtomicI64::new(epoch)));
    let sessions = PgConsoleSessions::new(pool, clock.clone());
    let directory = tempfile::tempdir().unwrap();
    let key_path = directory.path().join("kms-key");
    std::fs::write(&key_path, [0x52; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_path).unwrap());
    let cfg = AppConfig::load_from(
        directory.path(),
        &[
            ("JWT_SECRET_DEV".into(), "d".repeat(32)),
            ("JWT_SECRET_TENANT".into(), "t".repeat(32)),
            ("JWT_SECRET_OPS".into(), "o".repeat(32)),
        ]
        .into(),
    )
    .unwrap();
    let jwt = ConsoleJwt::from_config(&cfg.jwt.console, clock.clone())
        .unwrap()
        .unwrap();
    let cache = CacheClient::open(
        &std::env::var("MP_TEST_REDIS_URL").unwrap(),
        CacheKeyspace::new("test", Some(&format!("mp:stepup-test:{}:", Uuid::new_v4()))).unwrap(),
    )
    .unwrap();
    let runtime = ConsoleMfaEnrollment::new(
        sessions,
        cache.clone(),
        kms,
        "step-up-fixture".into(),
        Arc::new(jwt),
    );
    let identity = ConsoleIdentity {
        tenant_id: system,
        user_id: 330,
        public_id,
        session_id: session,
        kind: AccountKind::Operator,
        mfa: true,
    };
    let (first, simultaneous) = tokio::join!(
        runtime.require_recent(Audience::Ops, identity),
        runtime.require_recent(Audience::Ops, identity),
    );
    let first = first.unwrap_err();
    assert_eq!(first.code, ErrorCode::MfaRequired);
    let first_id = first.details.unwrap()["challenge_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        simultaneous.unwrap_err().details.unwrap()["challenge_id"],
        first_id
    );
    clock.0.store(epoch + 120, Ordering::Relaxed);
    let again = runtime
        .require_recent(Audience::Ops, identity)
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::MfaRequired);
    assert_eq!(again.details.unwrap()["challenge_id"], first_id);

    #[derive(QueryableByName)]
    struct Evidence {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        challenges: i64,
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        deadline: i64,
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        business_keys: i64,
    }
    let evidence: Evidence = diesel::sql_query(
        "SELECT count(*) AS challenges, max(extract(epoch FROM expires_at))::bigint AS deadline,
                (SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=$1 AND principal='u:330') AS business_keys
           FROM mp_auth.mfa_challenge WHERE console_tenant_id=$1 AND console_session_id=$2
             AND console_audience='mp-ops' AND subject_id='330' AND method='step_up_totp'",
    ).bind::<diesel::sql_types::Uuid,_>(system).bind::<diesel::sql_types::Uuid,_>(session)
      .get_result(&mut owner).unwrap();
    assert_eq!(
        (
            evidence.challenges,
            evidence.deadline,
            evidence.business_keys
        ),
        (1, epoch + 300, 0)
    );
    // Seed a proof from the upcoming verifier to exercise the write guard's timestamp and session checks.
    let key = format!("mp:stepup:{session}");
    let mut proof = json!({
        "audience":"mp-ops", "tenant_id":system,"user_id":330,"session_id":Uuid::now_v7(),"verified_at":epoch,
    });
    let mut connection = cache.connect().await.unwrap();
    connection
        .set(&key, &serde_json::to_vec(&proof).unwrap(), Some(300))
        .await
        .unwrap();
    let copied = runtime
        .require_recent(Audience::Ops, identity)
        .await
        .unwrap_err();
    assert_eq!(copied.details.unwrap()["challenge_id"], first_id);
    proof["session_id"] = json!(session);
    connection
        .set(&key, &serde_json::to_vec(&proof).unwrap(), Some(300))
        .await
        .unwrap();
    runtime
        .require_recent(Audience::Ops, identity)
        .await
        .unwrap();
    clock.0.store(epoch + 301, Ordering::Relaxed);
    let expired = runtime
        .require_recent(Audience::Ops, identity)
        .await
        .unwrap_err();
    assert_eq!(expired.code, ErrorCode::MfaRequired);
    assert_ne!(expired.details.unwrap()["challenge_id"], first_id);

    owner.batch_execute(&format!(
        "UPDATE mp_identity.console_session SET revoked_at=to_timestamp({epoch}+301) WHERE id='{session}'"
    )).unwrap();
    let revoked = runtime
        .require_recent(Audience::Ops, identity)
        .await
        .unwrap_err();
    assert_eq!(revoked.code, ErrorCode::TokenInvalid);
}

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

/// Computes a code a mobile authenticator would display for the fixture seed and time.
fn authenticator_code(secret: &[u8], timestamp: i64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).unwrap();
    mac.update(&(timestamp.div_euclid(30) as u64).to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 15);
    let value = u32::from_be_bytes(digest[offset..offset + 4].try_into().unwrap());
    format!("{:06}", (value & 0x7fff_ffff) % 1_000_000)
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
    let epoch = 1_900_000_000;
    let clock = Arc::new(TestClock(AtomicI64::new(epoch)));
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
        Arc::new(jwt()),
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
    let verify = |id, code: &str| {
        test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/api/v1/admin/auth/mfa:verify")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .set_json(json!({ "challenge_id": id, "totp": code }))
                .to_request(),
        )
    };
    for _ in 0..5 {
        let refused = verify(challenge, "invalid").await;
        assert_eq!(refused.status().as_u16(), 401);
        assert_eq!(
            test::read_body_json::<Value, _>(refused).await["code"],
            1104
        );
    }
    let seed = kms.unwrap(key_ref, &sealed).await.unwrap();
    let refused = verify(
        challenge,
        &authenticator_code(&seed, clock.now().timestamp()),
    )
    .await;
    assert_eq!(refused.status().as_u16(), 401);
    assert_eq!(
        test::read_body_json::<Value, _>(refused).await["code"],
        1104
    );

    clock.0.store(epoch + 600, Ordering::Relaxed);
    let expired = verify(
        challenge,
        &authenticator_code(&seed, clock.now().timestamp()),
    )
    .await;
    assert_eq!(expired.status().as_u16(), 401);
    assert_eq!(
        test::read_body_json::<Value, _>(expired).await["code"],
        1104
    );

    let replacement = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/mfa:enroll")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({}))
            .to_request(),
    )
    .await;
    assert_eq!(replacement.status().as_u16(), 200);
    let replacement = test::read_body_json::<Value, _>(replacement).await;
    let updated: Uuid =
        serde_json::from_value(replacement["data"]["challenge_id"].clone()).unwrap();
    assert_ne!(updated, challenge);
    let pending: String = cache.connect().await.unwrap().get(&key).await.unwrap();
    let pending: Value = serde_json::from_str(&pending).unwrap();
    let sealed: Vec<u8> = serde_json::from_value(pending["secret_enc"].clone()).unwrap();
    let seed = kms.unwrap(key_ref, &sealed).await.unwrap();
    let code = authenticator_code(&seed, clock.now().timestamp() - 30);
    let extra_login = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/login")
            .set_json(json!({ "username": "ops setup & test", "password": password }))
            .to_request(),
    )
    .await;
    assert_eq!(extra_login.status().as_u16(), 200);
    let extra_login = test::read_body_json::<Value, _>(extra_login).await;
    let extra_token = extra_login["data"]["access_token"].as_str().unwrap();
    let foreign_session = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/mfa:verify")
            .insert_header(("Authorization", format!("Bearer {extra_token}")))
            .set_json(json!({ "challenge_id": updated, "totp": code }))
            .to_request(),
    )
    .await;
    assert_eq!(foreign_session.status().as_u16(), 401);
    assert_eq!(
        test::read_body_json::<Value, _>(foreign_session).await["code"],
        1104
    );
    let stale = verify(challenge, &code).await;
    assert_eq!(stale.status().as_u16(), 401);
    assert_eq!(test::read_body_json::<Value, _>(stale).await["code"], 1104);

    owner.batch_execute(
        "CREATE FUNCTION public.reject_confirmed_session() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN RAISE EXCEPTION 'fixture rejects MFA upgrade'; END;
         $$;
         CREATE TRIGGER reject_confirmed_session BEFORE UPDATE OF mfa ON mp_identity.console_session
           FOR EACH ROW WHEN (NEW.user_id = 300) EXECUTE FUNCTION public.reject_confirmed_session();",
    ).unwrap();
    let failed = verify(updated, &code).await;
    assert_eq!(failed.status().as_u16(), 503);
    owner
        .batch_execute("DROP TRIGGER reject_confirmed_session ON mp_identity.console_session;")
        .unwrap();
    let verified = verify(updated, &code).await;
    assert_eq!(verified.status().as_u16(), 200);
    assert_eq!(verified.headers().get("Cache-Control").unwrap(), "no-store");
    let upgraded = test::read_body_json::<Value, _>(verified).await;
    let upgraded = upgraded["data"]["access_token"].as_str().unwrap();
    let upgraded_claims = jsonwebtoken::decode::<Value>(
        upgraded,
        &jsonwebtoken::DecodingKey::from_secret("o".repeat(32).as_bytes()),
        &validation,
    )
    .unwrap()
    .claims;
    assert_eq!(upgraded_claims["mfa"], true);
    assert_eq!(upgraded_claims["sid"], claims["sid"]);
    for (bearer, expected) in [(token, 401), (upgraded, 200)] {
        let response = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/api/v1/admin/menu/user")
                .insert_header(("Authorization", format!("Bearer {bearer}")))
                .to_request(),
        )
        .await;
        assert_eq!(response.status().as_u16(), expected);
    }
    #[derive(QueryableByName)]
    struct Verification {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        ok: bool,
    }
    let hashes: Vec<String> = serde_json::from_value(pending["recovery_hashes"].clone()).unwrap();
    let ok = diesel::sql_query(
        "SELECT mfa_enabled AND mfa_secret_enc = $1 AND mfa_recovery_hashes = $2
             AND mfa_last_step IS NOT NULL
             AND (SELECT attempts = 5 AND verified_at IS NULL FROM mp_auth.mfa_challenge WHERE id = $3)
             AS ok FROM public.users WHERE id = 300",
    )
    .bind::<diesel::sql_types::Binary, _>(sealed)
    .bind::<diesel::sql_types::Array<diesel::sql_types::Text>, _>(hashes)
    .bind::<diesel::sql_types::Uuid, _>(challenge)
    .get_result::<Verification>(&mut owner)
    .unwrap();
    assert!(ok.ok);
    let pending: Option<String> = cache.connect().await.unwrap().get(&key).await.unwrap();
    assert!(pending.is_none());
    let already_enrolled = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/mfa:enroll")
            .insert_header(("Authorization", format!("Bearer {upgraded}")))
            .set_json(json!({}))
            .to_request(),
    )
    .await;
    assert_eq!(already_enrolled.status().as_u16(), 403);
    assert_eq!(
        test::read_body_json::<Value, _>(already_enrolled).await["code"],
        1103
    );

    let refused = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/admin/auth/mfa:disable")
            .insert_header(("Authorization", format!("Bearer {upgraded}")))
            .set_json(json!({ "password": password, "totp": code }))
            .to_request(),
    )
    .await;
    assert_eq!(refused.status().as_u16(), 403);
    assert_eq!(
        test::read_body_json::<Value, _>(refused).await["code"],
        1103
    );
}

/// An Owner cannot disable MFA. Eligible staff prove both factors and lose their elevated sessions.
#[actix_web::test]
async fn disable_mfa_rechecks_owner_and_replaces_session_privileges() {
    use diesel::sql_types::{BigInt, Binary, Bool, Uuid as SqlUuid};
    use mp_server::surfaces::tenancy::PgTenantDirectory;

    let url = pg_test_db::fresh_database_url("console_mfa_disable");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let role = format!("disable_{}", Uuid::new_v4().simple());
    let password = "disable-fixture-pass";
    let hash = Argon2::default()
        .hash_password(
            password.as_bytes(),
            &SaltString::encode_b64(b"disable-fixture").unwrap(),
        )
        .unwrap()
        .to_string();
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'disable_fixture';
         GRANT mp_identity_app TO {role};
         INSERT INTO tenants (id,name,domain,state) VALUES ('{tenant}','Disable','disable.fixture.invalid','active');
         INSERT INTO users (id,tenant_id,username,email,password_hash,account_kind,mfa_enabled,mfa_recovery_hashes)
            VALUES (401,'{tenant}','staff','staff@disable.fixture.invalid','{hash}','tenant_staff',true,ARRAY['fixture-hash']),
                   (402,'{tenant}','dev_owner','owner@disable.fixture.invalid','{hash}','developer',true,ARRAY['fixture-hash']);
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES
            ('g','u:401','delegated_owner','{tenant}'), ('g','delegated_owner','tenant_owner','{tenant}');
         INSERT INTO mp_developer.developer_org (tenant_id,org_ref,name,owner_user_id,state)
            VALUES ('{tenant}','org_fixture_owner','Owner fixture',402,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role)
            SELECT id,402,'owner' FROM mp_developer.developer_org WHERE org_ref='org_fixture_owner';"
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(Some("disable_fixture")).unwrap();
    let pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let epoch = 1_900_000_000;
    let clock = Arc::new(TestClock(AtomicI64::new(epoch)));
    let sessions = PgConsoleSessions::new(pool.clone(), clock.clone());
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
        ConsoleJwt::from_config(&config.jwt.console, clock.clone())
            .unwrap()
            .unwrap()
    };
    let key_path = directory.path().join("disable-kms");
    std::fs::write(&key_path, [0x33; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_path).unwrap());
    let key_ref = "console-disable-fixture";
    let seed = b"12345678901234567890";
    let sealed = kms.wrap(key_ref, seed).await.unwrap();
    diesel::sql_query("UPDATE users SET mfa_secret_enc=$1, mfa_last_step=$2 WHERE id IN (401,402)")
        .bind::<Binary, _>(sealed)
        .bind::<BigInt, _>(epoch / 30 - 1)
        .execute(&mut owner)
        .unwrap();
    let current = sessions
        .issue(Audience::Tenant, tenant, 401, true)
        .await
        .unwrap();
    let other = sessions
        .issue(Audience::Tenant, tenant, 401, true)
        .await
        .unwrap();
    let token = jwt()
        .issue_access(Audience::Tenant, &current.identity)
        .unwrap();
    let other_token = jwt()
        .issue_access(Audience::Tenant, &other.identity)
        .unwrap();
    let dev = sessions
        .issue(Audience::Dev, tenant, 402, true)
        .await
        .unwrap();
    let dev_token = jwt().issue_access(Audience::Dev, &dev.identity).unwrap();
    let cache = CacheClient::open(
        &std::env::var("MP_TEST_REDIS_URL").expect("local Redis fixture"),
        CacheKeyspace::new("test", Some(&format!("mp:disable:{}:", Uuid::new_v4()))).unwrap(),
    )
    .unwrap();
    let mut chains = surfaces::SurfaceChains::offline();
    chains.console.verifier = Arc::new(JwtConsoleTokens::new(jwt(), Arc::new(sessions.clone())));
    chains.console.tenants = Arc::new(PgTenantDirectory::new(pool));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(ConsoleMfaEnrollment::new(
                sessions.clone(),
                cache,
                kms,
                key_ref.into(),
                Arc::new(jwt()),
            )))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([RoleSurface::Console]),
                    &chains,
                    |surface, prefix, cfg| {
                        surfaces::mount_all(surface, prefix, cfg);
                        if surface == Surface::Tenant {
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
    let disable = |password: &str, totp: &str| {
        test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/api/v1/tenant/auth/mfa:disable")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .set_json(json!({ "password": password, "totp": totp }))
                .to_request(),
        )
    };
    let code = authenticator_code(seed, epoch);
    let forbidden = disable(password, &code).await;
    assert_eq!(forbidden.status().as_u16(), 403);
    assert_eq!(
        test::read_body_json::<Value, _>(forbidden).await["code"],
        1103
    );
    let org_owner = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/dev/auth/mfa:disable")
            .insert_header(("Authorization", format!("Bearer {dev_token}")))
            .set_json(json!({ "password": password, "totp": code }))
            .to_request(),
    )
    .await;
    assert_eq!(org_owner.status().as_u16(), 403);
    assert_eq!(
        test::read_body_json::<Value, _>(org_owner).await["code"],
        1103
    );
    diesel::sql_query("DELETE FROM public.casbin_rule WHERE v2=$1 AND v0='delegated_owner'")
        .bind::<diesel::sql_types::Text, _>(tenant.to_string())
        .execute(&mut owner)
        .unwrap();
    let denied = disable("wrong password", &code).await;
    assert_eq!(denied.status().as_u16(), 401);
    assert_eq!(test::read_body_json::<Value, _>(denied).await["code"], 1100);
    let used = authenticator_code(seed, epoch - 30);
    let replayed = disable(password, &used).await;
    assert_eq!(replayed.status().as_u16(), 401);
    assert_eq!(
        test::read_body_json::<Value, _>(replayed).await["code"],
        1104
    );
    for _ in 0..3 {
        let invalid = disable(password, "not a code").await;
        assert_eq!(invalid.status().as_u16(), 401);
    }
    let burned = disable(password, &code).await;
    assert_eq!(burned.status().as_u16(), 401);
    assert_eq!(test::read_body_json::<Value, _>(burned).await["code"], 1104);
    clock.0.store(epoch + 300, Ordering::Relaxed);
    let new_code = authenticator_code(seed, epoch + 300);
    owner.batch_execute(
        "CREATE FUNCTION public.reject_disabled_session() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN RAISE EXCEPTION 'fixture rejects MFA downgrade'; END;
         $$;
         CREATE TRIGGER reject_disabled_session BEFORE UPDATE OF mfa ON mp_identity.console_session
           FOR EACH ROW WHEN (NEW.user_id = 401) EXECUTE FUNCTION public.reject_disabled_session();",
    ).unwrap();
    let failed = disable(password, &new_code).await;
    assert_eq!(failed.status().as_u16(), 503);
    let elevated = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/tenant/menu/user")
            .insert_header(("Authorization", format!("Bearer {other_token}")))
            .to_request(),
    )
    .await;
    assert_eq!(elevated.status().as_u16(), 200);
    owner
        .batch_execute("DROP TRIGGER reject_disabled_session ON mp_identity.console_session;")
        .unwrap();
    let disabled = disable(password, &new_code).await;
    assert_eq!(disabled.status().as_u16(), 200);
    assert_eq!(disabled.headers().get("Cache-Control").unwrap(), "no-store");
    let disabled = test::read_body_json::<Value, _>(disabled).await;
    let replacement = disabled["data"]["access_token"].as_str().unwrap();
    for (bearer, expected) in [
        (&token[..], 401),
        (&other_token[..], 401),
        (replacement, 200),
    ] {
        let response = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/api/v1/tenant/menu/user")
                .insert_header(("Authorization", format!("Bearer {bearer}")))
                .to_request(),
        )
        .await;
        assert_eq!(response.status().as_u16(), expected);
    }
    let rotated = sessions
        .rotate(Audience::Tenant, current.refresh.expose())
        .await
        .unwrap();
    assert_eq!(rotated.identity.session_id, current.identity.session_id);
    assert!(!rotated.identity.mfa);
    assert!(matches!(
        sessions
            .rotate(Audience::Tenant, other.refresh.expose())
            .await,
        Err(ErrorCode::TokenInvalid)
    ));
    #[derive(QueryableByName)]
    struct Cleared {
        #[diesel(sql_type = Bool)]
        ok: bool,
    }
    let cleared = diesel::sql_query(
        "SELECT NOT mfa_enabled AND mfa_secret_enc IS NULL AND mfa_last_step IS NULL
             AND cardinality(mfa_recovery_hashes)=0 AS ok FROM users WHERE tenant_id=$1 AND id=401",
    )
    .bind::<SqlUuid, _>(tenant)
    .get_result::<Cleared>(&mut owner)
    .unwrap();
    assert!(cleared.ok);
}
