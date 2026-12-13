//! Real PostgreSQL/HTTP contract for device-authorized native account login.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

use actix_web::{test, web, App};
use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use chrono::{DateTime, Duration, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    Connection, ExpressionMethods, PgConnection, QueryDsl, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use mp_server::{
    db::DbPool,
    repository::diesel_impl::{
        device_key::DeviceScope,
        device_session::{DeviceSessionProof, DeviceSessionRepository, IssuedDeviceSession},
    },
    roles::Surface,
    surfaces::{self, device_session::DeviceSessionVerifier},
    worker::Clock,
};
use serde_json::{json, Value};
use uuid::Uuid;

struct FixedClock(Mutex<DateTime<Utc>>);

impl Clock for FixedClock {
    /// Makes the session and request share one deterministic authority time.
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

struct LoginRun {
    responses: Vec<(u16, Value)>,
    bound_user: Option<Uuid>,
    expected_user: Uuid,
    expected_user_ref: String,
}

struct NativeFixture {
    url: String,
    pool: DbPool,
    now: DateTime<Utc>,
    issued: IssuedDeviceSession,
    tenant: Uuid,
    host: Uuid,
    device: Uuid,
    user: Uuid,
    user_ref: String,
}

#[actix_web::test]
async fn should_restore_a_device_login_using_a_delivered_email_otp_after_password_failures() {
    // Given an unbound device and an account whose next correct password requires OTP.
    let fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let email = "alice@example.test";
    for _ in 0..5 {
        let response = test::call_service(
            &app,
            signup_request(
                &fixture,
                "login",
                json!({"login_id": email, "password": "incorrect-fixture-password"}),
            )
            .to_request(),
        )
        .await;
        assert_eq!(response.status().as_u16(), 401);
        let body: Value = test::read_body_json(response).await;
        assert_eq!(body["code"], 1100);
    }
    let password = test::call_service(
        &app,
        signup_request(
            &fixture,
            "login",
            json!({"login_id": email, "password": "native_local_fixture_only"}),
        )
        .to_request(),
    )
    .await;
    let body: Value = test::read_body_json(password).await;
    assert_eq!(body["code"], 1104);

    // When the device requests the login code and uses the delivered code in place of the password.
    let issued = test::call_service(
        &app,
        signup_request(
            &fixture,
            "otp",
            json!({"login_id": email, "purpose": "login"}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(
        issued.status().as_u16(),
        200,
        "login OTP request should be accepted"
    );
    let receipt: Value = test::read_body_json(issued).await;
    assert!(receipt["data"].get("code").is_none());
    use mp_server::schema::mp_notify::mail_queue;
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    let params: Value = mail_queue::table
        .filter(mail_queue::tenant_id.eq(fixture.tenant))
        .filter(mail_queue::to_addr.eq(email))
        .filter(mail_queue::template.eq("native_login_otp"))
        .select(mail_queue::params)
        .first(&mut owner)
        .unwrap();
    let code = params["code"].as_str().expect("Notify login code");
    let input = json!({"login_id": email, "otp": code});
    let logged_in = test::call_service(
        &app,
        signup_request(&fixture, "login", input.clone()).to_request(),
    )
    .await;
    assert_eq!(logged_in.status().as_u16(), 200);
    let result: Value = test::read_body_json(logged_in).await;

    // Then the current device has the existing account and the code cannot be consumed again.
    assert_eq!(result["data"]["user_ref"], fixture.user_ref);
    let binding = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        fixture.issued.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(binding.user_id, Some(fixture.user));
    let replay =
        test::call_service(&app, signup_request(&fixture, "login", input).to_request()).await;
    assert_eq!(replay.status().as_u16(), 401);
    let password_again = test::call_service(
        &app,
        signup_request(
            &fixture,
            "login",
            json!({"login_id": email, "password": "native_local_fixture_only"}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(
        password_again.status().as_u16(),
        200,
        "successful OTP resets the password counter"
    );
}

#[actix_web::test]
async fn should_return_the_same_login_otp_receipt_without_sending_mail_to_an_unknown_account() {
    let fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let mut receipts: Vec<Value> = Vec::new();
    for email in ["alice@example.test", "missing@example.test"] {
        let issued = test::call_service(
            &app,
            signup_request(
                &fixture,
                "otp",
                json!({"login_id": email, "purpose": "login"}),
            )
            .to_request(),
        )
        .await;
        assert_eq!(issued.status().as_u16(), 200);
        receipts.push(test::read_body_json(issued).await);
    }
    assert_eq!(receipts[0], receipts[1]);
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    use mp_server::schema::mp_notify::mail_queue;
    let recipients: Vec<String> = mail_queue::table
        .filter(mail_queue::tenant_id.eq(fixture.tenant))
        .select(mail_queue::to_addr)
        .load(&mut owner)
        .unwrap();
    assert_eq!(recipients, ["alice@example.test"]);
    let limited = test::call_service(
        &app,
        signup_request(
            &fixture,
            "otp",
            json!({"login_id": "missing@example.test", "purpose": "register"}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(
        limited.status().as_u16(),
        429,
        "both purposes share the same destination quota"
    );
}

#[actix_web::test]
async fn should_keep_registration_codes_out_of_the_login_scope_even_for_an_existing_email() {
    let fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let email = "alice@example.test";
    let issued = test::call_service(
        &app,
        signup_request(
            &fixture,
            "otp",
            json!({"login_id": email, "purpose": "register"}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(issued.status().as_u16(), 200);
    let code = queued_registration_code(&fixture, email);
    let wrong_purpose = test::call_service(
        &app,
        signup_request(&fixture, "login", json!({"login_id": email, "otp": code})).to_request(),
    )
    .await;
    assert_eq!(wrong_purpose.status().as_u16(), 401);
    let register = test::call_service(&app, signup_request(&fixture, "register",
        json!({"login_id":email,"login_id_kind":"email","password":"reg_fixture_password","otp":code})).to_request()).await;
    assert_eq!(
        register.status().as_u16(),
        409,
        "the matching registration challenge still verified"
    );
}

#[actix_web::test]
async fn should_enforce_the_existing_device_quota_when_an_email_login_code_is_valid() {
    let fixture = native_fixture(10);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let email = "alice@example.test";
    let issued = test::call_service(
        &app,
        signup_request(
            &fixture,
            "otp",
            json!({"login_id": email, "purpose": "login"}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(issued.status().as_u16(), 200);
    let code = queued_registration_code(&fixture, email);
    let refused = test::call_service(
        &app,
        signup_request(&fixture, "login", json!({"login_id": email, "otp": code})).to_request(),
    )
    .await;
    assert_eq!(refused.status().as_u16(), 403);
    let body: Value = test::read_body_json(refused).await;
    assert_eq!(body["code"], 1206);
    let binding = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        fixture.issued.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(binding.user_id, None);
}

#[actix_web::test]
async fn should_enforce_the_password_lockout_even_if_a_valid_login_code_was_already_issued() {
    let fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let email = "alice@example.test";
    let issued = test::call_service(
        &app,
        signup_request(
            &fixture,
            "otp",
            json!({"login_id": email, "purpose": "login"}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(issued.status().as_u16(), 200);
    let code = queued_registration_code(&fixture, email);
    let wrong = json!({"login_id": email, "password": "incorrect-local-fixture"});
    for status in [401, 401, 401, 401, 401, 401, 401, 401, 401, 429] {
        let result = test::call_service(
            &app,
            signup_request(&fixture, "login", wrong.clone()).to_request(),
        )
        .await;
        assert_eq!(result.status().as_u16(), status);
    }
    let refused = test::call_service(
        &app,
        signup_request(&fixture, "login", json!({"login_id": email, "otp": code})).to_request(),
    )
    .await;
    assert_eq!(refused.status().as_u16(), 429);
    let binding = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        fixture.issued.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(binding.user_id, None);
}

#[actix_web::test]
async fn should_register_with_delivered_email_otp_and_assign_a_public_username() {
    // Given an unbound browser device and an unused email address in its tenant.
    let fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let device = format!("Device {}", fixture.issued.token.expose());
    let email = "new-user@example.test";

    // When the device requests a code and uses the delivered code to register.
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/oauth2/native:otp")
            .insert_header(("Authorization", device.as_str()))
            .set_json(json!({"login_id": email, "purpose": "register"}))
            .to_request(),
    )
    .await;
    assert_eq!(response.status().as_u16(), 200, "OTP issuance route");
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    let issuance: Value = test::read_body_json(response).await;
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    use mp_server::schema::mp_notify::mail_queue;
    let params: Value = mail_queue::table
        .filter(mail_queue::tenant_id.eq(fixture.tenant))
        .filter(mail_queue::to_addr.eq(email))
        .select(mail_queue::params)
        .first(&mut owner)
        .expect("OTP intent in the tenant's Notify outbox");
    let otp = params["code"].as_str().expect("code in delivery payload");
    assert_eq!(otp.len(), 6);
    assert!(otp.bytes().all(|byte| byte.is_ascii_digit()));
    assert!(issuance["data"].get("code").is_none());
    let registration = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/oauth2/native:register")
            .insert_header(("Authorization", device.as_str()))
            .set_json(json!({"login_id": email, "login_id_kind": "email",
                "password": "native_new_test_password", "otp": otp}))
            .to_request(),
    )
    .await;
    assert_eq!(
        registration.status().as_u16(),
        200,
        "native registration route"
    );
    assert_eq!(
        registration.headers().get("cache-control").unwrap(),
        "no-store"
    );
    let result: Value = test::read_body_json(registration).await;

    // Then the database, the public identity, and the live device session agree.
    use mp_server::schema::mp_auth::mp_user;
    let (id, user_ref, username, password_hash): (Uuid, String, String, Option<String>) =
        mp_user::table
            .filter(mp_user::tenant_id.eq(fixture.tenant))
            .filter(mp_user::login_id.eq(email))
            .filter(mp_user::source.eq("native"))
            .select((
                mp_user::id,
                mp_user::user_ref,
                mp_user::username,
                mp_user::password_hash,
            ))
            .first(&mut owner)
            .unwrap();
    assert_eq!(result["data"]["user_ref"], user_ref);
    assert_eq!(result["data"]["username"], username);
    assert_eq!(username.len(), 16);
    assert!(username.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    assert!(username.bytes().any(|byte| byte.is_ascii_alphabetic()));
    assert!(username.bytes().any(|byte| byte.is_ascii_digit()));
    assert!(password_hash.unwrap().starts_with("$argon2id$"));
    let binding = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        fixture.issued.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(binding.user_id, Some(id));
}

#[actix_web::test]
async fn should_rate_limit_registration_otp_in_the_recipient_minute_and_day() {
    // Given a proven device, a fixed authority clock and one delivery destination.
    let mut fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock.clone())))
            .await;
    let requests = [(0, "new@example.test", 200), (1, "NEW@example.test", 429)]
        .into_iter()
        .chain((1..10).map(|minute| (minute * 60, "new@example.test", 200)))
        .chain([
            (600, "new@example.test", 429),
            (86_400, "new@example.test", 200),
        ]);

    // When repeated requests cross the minute and rolling day boundaries.
    for (seconds, login_id, expected) in requests {
        let now = fixture.now + Duration::seconds(seconds);
        *clock.0.lock().unwrap() = now;
        if now >= fixture.issued.expires_at {
            fixture.issued = DeviceSessionRepository::issue(
                &mut fixture.pool.get().unwrap(),
                DeviceScope {
                    tenant_id: fixture.tenant,
                    host_app_id: fixture.host,
                },
                DeviceSessionProof {
                    device_key_id: fixture.device,
                    public_key: &[2; 32],
                    host_session_id: None,
                },
                now,
            )
            .unwrap();
        }
        let result = test::call_service(
            &app,
            signup_request(
                &fixture,
                "otp",
                json!({
                    "login_id": login_id, "purpose": "register",
                }),
            )
            .to_request(),
        )
        .await;
        // Then case variants share the same bucket and neither limit queues a message.
        assert_eq!(result.status().as_u16(), expected, "offset {seconds}");
    }
    use mp_server::schema::mp_notify::mail_queue;
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    let count: i64 = mail_queue::table
        .filter(mail_queue::tenant_id.eq(fixture.tenant))
        .count()
        .first(&mut owner)
        .unwrap();
    assert_eq!(count, 11);
}

#[actix_web::test]
async fn should_exhaust_five_registration_code_attempts_without_binding_the_device() {
    // Given the current delivered OTP for a not-yet-bound device.
    let fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let email = "retry@example.test";
    let result = test::call_service(
        &app,
        signup_request(
            &fixture,
            "otp",
            json!({
                "login_id": email, "purpose": "register",
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(result.status().as_u16(), 200);
    let otp = queued_registration_code(&fixture, email);
    let wrong = if otp == "000000" { "111111" } else { "000000" };

    // When five wrong codes are submitted and the correct code is subsequently used.
    for code in std::iter::repeat_n(wrong, 5).chain([otp.as_str()]) {
        let result = test::call_service(&app, signup_request(&fixture, "register", json!({
            "login_id": email, "login_id_kind": "email", "password": "retry_password", "otp": code,
        })).to_request()).await;
        assert_eq!(result.status().as_u16(), 401);
        let body: Value = test::read_body_json(result).await;
        assert_eq!(body["code"], 1104);
    }

    // Then the correct code remains unusable and the original session stays unbound.
    let binding = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        fixture.issued.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(binding.user_id, None);
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    use mp_server::schema::mp_auth::mfa_challenge;
    let attempts: i32 = mfa_challenge::table
        .select(mfa_challenge::attempts)
        .first(&mut owner)
        .unwrap();
    assert_eq!(attempts, 5);
}

#[actix_web::test]
async fn should_consume_registration_otp_without_replacing_an_existing_user() {
    // Given an email already registered in the tenant and a newly proven device.
    let fixture = native_fixture(0);
    let clock = Arc::new(FixedClock(Mutex::new(fixture.now)));
    let app =
        test::init_service(App::new().configure(auth_config(fixture.pool.clone(), clock))).await;
    let email = "alice@example.test";
    let issued = test::call_service(
        &app,
        signup_request(
            &fixture,
            "otp",
            json!({
                "login_id": email, "purpose": "register",
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(issued.status().as_u16(), 200);
    let otp = queued_registration_code(&fixture, email);

    // When the valid OTP is submitted twice for registration.
    for expected in [409, 401] {
        let result = test::call_service(&app, signup_request(&fixture, "register", json!({
            "login_id": email, "login_id_kind": "email", "password": "duplicate_password", "otp": otp,
        })).to_request()).await;
        assert_eq!(result.status().as_u16(), expected);
    }

    // Then the OTP is consumed once and neither attempt grants the device access to the existing account.
    let binding = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        fixture.issued.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(binding.user_id, None);
}

/// Uses the current device credential for either native registration step.
fn signup_request(fixture: &NativeFixture, operation: &str, body: Value) -> test::TestRequest {
    test::TestRequest::post()
        .uri(&format!("/oauth2/native:{operation}"))
        .insert_header((
            "Authorization",
            format!("Device {}", fixture.issued.token.expose()),
        ))
        .set_json(body)
}

/// Reads the isolated Notify sink as the fixture owner without returning the code through Auth.
fn queued_registration_code(fixture: &NativeFixture, email: &str) -> String {
    use mp_server::schema::mp_notify::mail_queue;
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    let params: Value = mail_queue::table
        .filter(mail_queue::tenant_id.eq(fixture.tenant))
        .filter(mail_queue::to_addr.eq(email))
        .select(mail_queue::params)
        .first(&mut owner)
        .unwrap();
    params["code"]
        .as_str()
        .expect("code in delivery payload")
        .to_owned()
}

/// Uses exactly the same Auth surface assembly for sequential and concurrent requests.
fn auth_config(pool: DbPool, clock: Arc<FixedClock>) -> impl FnOnce(&mut web::ServiceConfig) {
    move |cfg| {
        cfg.app_data(web::Data::new(DeviceSessionVerifier::new(pool, clock)));
        surfaces::configure(
            cfg,
            &BTreeSet::from([Surface::OAuth]),
            &surfaces::SurfaceChains::offline(),
            surfaces::mount_all,
        );
    }
}

/// Runs ordered login attempts against the production route with one real proven device.
async fn login_attempts(attempts: &[(&str, &str)]) -> LoginRun {
    let timed: Vec<_> = attempts
        .iter()
        .map(|(id, password)| (*id, *password, 0))
        .collect();
    login_attempts_at(&timed).await
}

/// Advances request time explicitly without sleeping while preserving the same device session.
async fn login_attempts_at(attempts: &[(&str, &str, i64)]) -> LoginRun {
    login_attempts_with_existing_devices(attempts, 0).await
}

/// Seeds active devices in the same native account to exercise the authoritative quota.
fn native_fixture(occupied: usize) -> NativeFixture {
    // Given an unbound native device and a tenant-scoped account.
    let url = pg_test_db::fresh_database_url("native_login");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let user = Uuid::now_v7();
    let other_user = Uuid::now_v7();
    let user_ref = PublicIdKind::EndUser.encode(user.as_u128());
    let other_user_ref = PublicIdKind::EndUser.encode(other_user.as_u128());
    let role = format!("native_login_{}", Uuid::new_v4().simple());
    let password = "native_local_fixture_only";
    let salt = SaltString::encode_b64(&[7; 16]).unwrap();
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .unwrap()
        .to_string();
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_native_fixture';
         GRANT mp_auth_app TO {role};
         INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Native','native-{tenant}.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source)
         VALUES ('{host}','{tenant}','native-{host}','Native',ARRAY['web'],'native');
         INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source,login_id,login_id_kind,password_hash)
         VALUES ('{user}','{tenant}','{user_ref}','native','alice@example.test','email','{hash}'),
           ('{other_user}','{tenant}','{other_user_ref}','native','bob@example.test','email','{hash}');
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key)
         VALUES ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    for index in 0..occupied {
        let hash_byte = format!("{:02x}", index + 32);
        owner.batch_execute(&format!(
            "INSERT INTO mp_auth.device_key(tenant_id,host_app_id,user_id,device_hash,public_key)
             VALUES ('{tenant}','{host}','{user}',decode(repeat('{hash_byte}',32),'hex'),decode(repeat('02',32),'hex'));"
        )).unwrap();
    }
    let mut restricted_url = reqwest::Url::parse(&url).unwrap();
    restricted_url.set_username(&role).unwrap();
    restricted_url
        .set_password(Some("local_native_fixture"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted_url.as_str()))
        .unwrap();
    let mut connection = pool.get().unwrap();
    let now = Utc::now();
    let issued = DeviceSessionRepository::issue(
        &mut connection,
        DeviceScope {
            tenant_id: tenant,
            host_app_id: host,
        },
        DeviceSessionProof {
            device_key_id: device,
            public_key: &[2; 32],
            host_session_id: None,
        },
        now,
    )
    .unwrap();
    drop(connection);
    NativeFixture {
        url,
        pool,
        now,
        issued,
        tenant,
        host,
        device,
        user,
        user_ref,
    }
}

/// Executes sequential requests against a reusable isolated native account fixture.
async fn login_attempts_with_existing_devices(
    attempts: &[(&str, &str, i64)],
    occupied: usize,
) -> LoginRun {
    let NativeFixture {
        pool,
        now,
        issued,
        device,
        user,
        user_ref,
        ..
    } = native_fixture(occupied);
    let clock = Arc::new(FixedClock(Mutex::new(now)));
    let app =
        test::init_service(App::new().configure(auth_config(pool.clone(), clock.clone()))).await;

    let mut responses = Vec::new();
    for (login_id, supplied_password, seconds) in attempts {
        *clock.0.lock().unwrap() = now + Duration::seconds(*seconds);
        let response = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/oauth2/native:login")
                .insert_header(("Authorization", format!("Device {}", issued.token.expose())))
                .set_json(json!({ "login_id": login_id, "password": supplied_password }))
                .to_request(),
        )
        .await;
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        let status = response.status().as_u16();
        responses.push((status, test::read_body_json(response).await));
    }
    let bound =
        DeviceSessionRepository::lookup(&mut pool.get().unwrap(), issued.token.expose(), now)
            .unwrap()
            .unwrap();
    assert_eq!(bound.device_key_id, device);
    LoginRun {
        responses,
        bound_user: bound.user_id,
        expected_user: user,
        expected_user_ref: user_ref,
    }
}

/// The default ten-device limit also applies to native accounts, not just mapped hosts.
#[actix_web::test]
async fn should_refuse_eleventh_native_device_without_changing_current_session() {
    let outcome = login_attempts_with_existing_devices(
        &[("alice@example.test", "native_local_fixture_only", 0)],
        10,
    )
    .await;
    assert_eq!(
        outcome.responses[0].1["code"], 1206,
        "{}",
        outcome.responses[0].1
    );
    assert_eq!(outcome.bound_user, None);
}

/// The last free slot is usable and logging in again does not consume another slot.
#[actix_web::test]
async fn should_allow_tenth_native_device_and_reuse_its_bound_session() {
    let outcome = login_attempts_with_existing_devices(
        &[
            ("alice@example.test", "native_local_fixture_only", 0),
            ("alice@example.test", "native_local_fixture_only", 1),
        ],
        9,
    )
    .await;
    assert_eq!(outcome.responses.len(), 2);
    for (status, body) in outcome.responses {
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["data"]["user_ref"], outcome.expected_user_ref);
    }
    assert_eq!(outcome.bound_user, Some(outcome.expected_user));
}

/// Password knowledge cannot move an already bound device session to another account.
#[actix_web::test]
async fn should_reject_account_switch_without_native_logout() {
    let outcome = login_attempts(&[
        ("alice@example.test", "native_local_fixture_only"),
        ("bob@example.test", "native_local_fixture_only"),
    ])
    .await;
    assert_eq!(outcome.responses[0].0, 200);
    assert_eq!(outcome.responses[1].0, 403, "{}", outcome.responses[1].1);
    assert_eq!(outcome.responses[1].1["code"], 1103);
    assert_eq!(outcome.bound_user, Some(outcome.expected_user));
}

/// Two proven devices racing for one remaining account slot cannot both bind.
#[actix_web::test]
async fn should_grant_only_one_remaining_slot_to_concurrent_native_logins() {
    let fixture = native_fixture(9);
    let second_device = Uuid::now_v7();
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    let tenant = fixture.tenant;
    let host = fixture.host;
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key)
         VALUES ('{second_device}','{tenant}','{host}',decode(repeat('fe',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    let second = DeviceSessionRepository::issue(
        &mut fixture.pool.get().unwrap(),
        DeviceScope {
            tenant_id: tenant,
            host_app_id: host,
        },
        DeviceSessionProof {
            device_key_id: second_device,
            public_key: &[2; 32],
            host_session_id: None,
        },
        fixture.now,
    )
    .unwrap();
    let app = test::init_service(App::new().configure(auth_config(
        fixture.pool.clone(),
        Arc::new(FixedClock(Mutex::new(fixture.now))),
    )))
    .await;
    let request = |token: &str| {
        test::TestRequest::post()
        .uri("/oauth2/native:login")
        .insert_header(("Authorization", format!("Device {token}")))
        .set_json(json!({ "login_id": "alice@example.test", "password": "native_local_fixture_only" }))
        .to_request()
    };
    let (left, right) = tokio::join!(
        test::call_service(&app, request(fixture.issued.token.expose())),
        test::call_service(&app, request(second.token.expose())),
    );
    let mut codes = Vec::new();
    for response in [left, right] {
        let body: Value = test::read_body_json(response).await;
        codes.push(body["code"].as_i64().unwrap());
    }
    codes.sort_unstable();
    assert_eq!(codes, [0, 1206]);
    let mut newly_bound = 0;
    for token in [&fixture.issued.token, &second.token] {
        let binding = DeviceSessionRepository::lookup(
            &mut fixture.pool.get().unwrap(),
            token.expose(),
            fixture.now,
        )
        .unwrap()
        .unwrap();
        if binding.user_id == Some(fixture.user) {
            newly_bound += 1;
        }
    }
    assert_eq!(newly_bound, 1);
    use mp_server::schema::mp_auth::device_key::dsl;
    let count: i64 = dsl::device_key
        .filter(dsl::tenant_id.eq(tenant))
        .filter(dsl::user_id.eq(Some(fixture.user)))
        .filter(dsl::state.eq("active"))
        .count()
        .get_result(&mut owner)
        .unwrap();
    assert_eq!(count, 10);
}

/// Explicit tenant plans override the fallback ten-device quota under restricted Auth roles.
#[actix_web::test]
async fn should_enforce_the_current_native_tenant_plan_device_limit() {
    let fixture = native_fixture(1);
    let plan = Uuid::now_v7();
    let tenant = fixture.tenant;
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    owner.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_plan(id,name,max_devices_per_user) VALUES ('{plan}','native-plan-{plan}',1);
         UPDATE public.tenants SET plan_id = '{plan}' WHERE id = '{tenant}';"
    )).unwrap();
    let app = test::init_service(App::new().configure(auth_config(
        fixture.pool.clone(),
        Arc::new(FixedClock(Mutex::new(fixture.now))),
    )))
    .await;
    let response = test::call_service(&app, test::TestRequest::post()
        .uri("/oauth2/native:login")
        .insert_header(("Authorization", format!("Device {}", fixture.issued.token.expose())))
        .set_json(json!({ "login_id": "alice@example.test", "password": "native_local_fixture_only" }))
        .to_request()).await;
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 1206, "{body}");
    let binding = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        fixture.issued.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(binding.user_id, None);
}

/// Manages only current-host native device bindings and protects new logins from old logout requests.
#[actix_web::test]
async fn should_list_and_log_out_only_an_exact_native_device_binding() {
    let fixture = native_fixture(1);
    let mut owner = PgConnection::establish(&fixture.url).unwrap();
    let outside_host = Uuid::now_v7();
    let outside_device = Uuid::now_v7();
    let other_account_device = Uuid::now_v7();
    let tenant = fixture.tenant;
    let user = fixture.user;
    let host = fixture.host;
    owner.batch_execute(&format!(
        "INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source)
         VALUES ('{outside_host}','{tenant}','native-outside','Other host',ARRAY['web'],'native');
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,user_id,device_hash,public_key)
         VALUES ('{outside_device}','{tenant}','{outside_host}','{user}',decode(repeat('02',32),'hex'),decode(repeat('02',32),'hex'));
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,user_id,device_hash,public_key)
         SELECT '{other_account_device}','{tenant}','{host}',id,decode(repeat('03',32),'hex'),decode(repeat('02',32),'hex')
         FROM mp_auth.mp_user WHERE tenant_id='{tenant}' AND login_id='bob@example.test';"
    )).unwrap();
    let token = fixture.issued.token.expose();
    let app = test::init_service(App::new().configure(auth_config(
        fixture.pool.clone(),
        Arc::new(FixedClock(Mutex::new(fixture.now))),
    )))
    .await;
    let read = || {
        test::TestRequest::get()
            .uri("/oauth2/session/devices")
            .insert_header(("Authorization", format!("Device {token}")))
            .to_request()
    };
    let remove = |device: &str, revision: &str| {
        test::TestRequest::post()
            .uri("/oauth2/session/devices:logout")
            .insert_header(("Authorization", format!("Device {token}")))
            .set_json(json!({"device_key_ref":device,"revision":revision}))
            .to_request()
    };
    assert_eq!(
        test::call_service(&app, read()).await.status().as_u16(),
        403
    );
    let login = test::call_service(
        &app,
        signup_request(
            &fixture,
            "login",
            json!({"login_id":"alice@example.test","password":"native_local_fixture_only"}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(login.status().as_u16(), 200);
    let listed = test::call_service(&app, read()).await;
    assert_eq!(listed.status().as_u16(), 200);
    assert_eq!(listed.headers().get("cache-control").unwrap(), "no-store");
    let body: Value = test::read_body_json(listed).await;
    let devices = body["data"]["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0]["is_current"], true);
    assert_eq!(
        devices[0]["device_key_ref"],
        PublicIdKind::DeviceKey.encode(fixture.device.as_u128())
    );
    assert_eq!(devices[1]["is_current"], false);
    let target = devices[1]["device_key_ref"].as_str().unwrap();
    let revision = devices[1]["revision"].as_str().unwrap();
    let device_id = Uuid::from_u128(PublicIdKind::DeviceKey.decode(target).unwrap());
    let issue = |conn: &mut PgConnection| {
        DeviceSessionRepository::issue(
            conn,
            DeviceScope {
                tenant_id: tenant,
                host_app_id: fixture.host,
            },
            DeviceSessionProof {
                device_key_id: device_id,
                public_key: &[2; 32],
                host_session_id: None,
            },
            fixture.now,
        )
        .unwrap()
    };
    let target_session = issue(&mut owner);
    for foreign in [outside_device, other_account_device] {
        let reference = PublicIdKind::DeviceKey.encode(foreign.as_u128());
        assert_eq!(
            test::call_service(&app, remove(&reference, revision))
                .await
                .status()
                .as_u16(),
            404
        );
    }
    assert_eq!(
        test::call_service(
            &app,
            remove(devices[0]["device_key_ref"].as_str().unwrap(), revision)
        )
        .await
        .status()
        .as_u16(),
        404
    );
    assert_eq!(
        test::call_service(&app, remove(target, revision))
            .await
            .status()
            .as_u16(),
        200
    );
    assert!(DeviceSessionRepository::lookup(
        &mut owner,
        target_session.token.expose(),
        fixture.now
    )
    .unwrap()
    .is_none());
    let after: Value = test::read_body_json(test::call_service(&app, read()).await).await;
    assert_eq!(after["data"]["devices"].as_array().unwrap().len(), 1);

    // A new login on the same enrollment must survive a retry of the old logout.
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.device_key SET user_id='{user}' WHERE id='{device_id}';"
        ))
        .unwrap();
    let replacement = issue(&mut owner);
    assert_eq!(
        test::call_service(&app, remove(target, revision))
            .await
            .status()
            .as_u16(),
        409
    );
    assert!(
        DeviceSessionRepository::lookup(&mut owner, replacement.token.expose(), fixture.now)
            .unwrap()
            .is_some()
    );
    assert!(
        DeviceSessionRepository::lookup(&mut owner, token, fixture.now)
            .unwrap()
            .is_some()
    );
}

/// Logout retires the old credential while retaining the enrolled device for another account.
#[actix_web::test]
async fn should_require_a_new_device_session_when_logging_into_another_account_after_logout() {
    let fixture = native_fixture(0);
    let app = test::init_service(App::new().configure(auth_config(
        fixture.pool.clone(),
        Arc::new(FixedClock(Mutex::new(fixture.now))),
    )))
    .await;
    let request = |path: &str, token: &str, body: Value| {
        test::TestRequest::post()
            .uri(path)
            .insert_header(("Authorization", format!("Device {token}")))
            .set_json(body)
            .to_request()
    };
    let first = test::call_service(
        &app,
        request(
            "/oauth2/native:login",
            fixture.issued.token.expose(),
            json!({ "login_id": "alice@example.test", "password": "native_local_fixture_only" }),
        ),
    )
    .await;
    assert_eq!(first.status().as_u16(), 200);
    let logout = test::call_service(
        &app,
        request(
            "/oauth2/session:logout",
            fixture.issued.token.expose(),
            json!({}),
        ),
    )
    .await;
    assert_eq!(logout.status().as_u16(), 200);
    let stale = test::call_service(
        &app,
        request(
            "/oauth2/native:login",
            fixture.issued.token.expose(),
            json!({ "login_id": "bob@example.test", "password": "native_local_fixture_only" }),
        ),
    )
    .await;
    assert_eq!(stale.status().as_u16(), 401);
    let body: Value = test::read_body_json(stale).await;
    assert_eq!(body["code"], 3414);

    let renewed = DeviceSessionRepository::issue(
        &mut fixture.pool.get().unwrap(),
        DeviceScope {
            tenant_id: fixture.tenant,
            host_app_id: fixture.host,
        },
        DeviceSessionProof {
            device_key_id: fixture.device,
            public_key: &[2; 32],
            host_session_id: None,
        },
        fixture.now,
    )
    .unwrap();
    let second = test::call_service(
        &app,
        request(
            "/oauth2/native:login",
            renewed.token.expose(),
            json!({ "login_id": "bob@example.test", "password": "native_local_fixture_only" }),
        ),
    )
    .await;
    let status = second.status().as_u16();
    let body: Value = test::read_body_json(second).await;
    assert_eq!(status, 200, "{body}");
    let bob = PublicIdKind::EndUser
        .decode(body["data"]["user_ref"].as_str().unwrap())
        .map(Uuid::from_u128)
        .unwrap();
    assert_ne!(bob, fixture.user);
    let current = DeviceSessionRepository::lookup(
        &mut fixture.pool.get().unwrap(),
        renewed.token.expose(),
        fixture.now,
    )
    .unwrap()
    .unwrap();
    assert_eq!(current.device_key_id, fixture.device);
    assert_eq!(current.user_id, Some(bob));
    assert_eq!(
        DeviceSessionRepository::lookup(
            &mut fixture.pool.get().unwrap(),
            fixture.issued.token.expose(),
            fixture.now
        )
        .unwrap(),
        None
    );
}

/// A ten-failure lock persists through requests and ends exactly fifteen minutes later.
#[actix_web::test]
async fn should_lock_native_login_for_fifteen_minutes_after_ten_failures() {
    let mut attempts = vec![("alice@example.test", "wrong_fixture_password", 0); 10];
    attempts.push(("alice@example.test", "native_local_fixture_only", 899));
    attempts.push(("alice@example.test", "native_local_fixture_only", 900));
    let outcome = login_attempts_at(&attempts).await;
    assert_eq!(outcome.responses[9].0, 429, "{}", outcome.responses[9].1);
    assert_eq!(outcome.responses[9].1["code"], 1005);
    assert_eq!(outcome.responses[10].0, 429, "{}", outcome.responses[10].1);
    assert_eq!(outcome.responses[10].1["code"], 1005);
    assert_eq!(outcome.responses[11].0, 200, "{}", outcome.responses[11].1);
    assert_eq!(outcome.bound_user, Some(outcome.expected_user));
}

/// An unbound, proven device can bind a native account through the production Auth route.
#[actix_web::test]
async fn should_bind_native_account_and_current_device_session_after_password_login() {
    let outcome = login_attempts(&[("alice@example.test", "native_local_fixture_only")]).await;
    assert_eq!(outcome.responses[0].0, 200, "{}", outcome.responses[0].1);
    assert_eq!(
        outcome.responses[0].1["data"]["user_ref"],
        outcome.expected_user_ref
    );
    assert_eq!(outcome.bound_user, Some(outcome.expected_user));
}

/// Rejected requests must commit their failure counter before the next device request.
#[actix_web::test]
async fn should_require_otp_after_five_wrong_passwords_without_binding_the_device() {
    let mut attempts = vec![("alice@example.test", "wrong_fixture_password"); 5];
    attempts.push(("alice@example.test", "native_local_fixture_only"));
    let outcome = login_attempts(&attempts).await;
    for (status, body) in &outcome.responses[..5] {
        assert_eq!(*status, 401, "{body}");
        assert_eq!(body["code"], 1100);
    }
    assert_eq!(
        outcome.responses[5].1["code"], 1104,
        "{}",
        outcome.responses[5].1
    );
    assert_eq!(outcome.bound_user, None);
}
