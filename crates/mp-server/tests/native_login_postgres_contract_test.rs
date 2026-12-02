//! Native account login through the production OAuth scope and restricted PostgreSQL role.
#![cfg(feature = "miniapp-sdk-oauth")]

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
    sql_types::{Text, Uuid as SqlUuid},
    Connection, PgConnection, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use mp_server::{
    repository::diesel_impl::{
        device_key::DeviceScope,
        device_session::{DeviceSessionProof, DeviceSessionRepository},
        native_otp::{NativeOtpContext, NativeOtpIssuance, NativeOtpPurpose, NativeOtpRepository},
    },
    roles::Surface,
    security::kms::LocalKmsEnvelope,
    services::tenant_key::TenantKeyService,
    surfaces::{self, device_session::DeviceSessionVerifier},
    worker::Clock,
};
use serde_json::{json, Value};
use uuid::Uuid;

struct LoginClock(Mutex<DateTime<Utc>>);

impl Clock for LoginClock {
    /// Returns the configured Auth instant for expiry and throttling.
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// Uses the exact anonymous receipt and verifies password failures, OTP recovery and timed lockout.
#[actix_web::test]
async fn should_log_in_native_accounts_and_enforce_shared_attempt_limits() {
    let url = pg_test_db::fresh_database_url("native_login");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let mapped = Uuid::now_v7();
    let user = Uuid::now_v7();
    let device = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    let mapped_device = Uuid::now_v7();
    let login = format!("native_login_{}", Uuid::new_v4().simple());
    let now = DateTime::from_timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    owner.batch_execute(&format!(
        "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app TO {login};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}','Native','native-login.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source) VALUES
           ('{host}','{tenant}','native-login-host','Native',ARRAY['ios'],'native'),
           ('{mapped}','{tenant}','mapped-login-host','Mapped',ARRAY['ios'],'host');
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex')),
           ('{sibling}','{tenant}','{host}',decode(repeat('03',32),'hex'),decode(repeat('02',32),'hex')),
           ('{mapped_device}','{tenant}','{mapped}',decode(repeat('04',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    let contact = "member@example.org";
    let password = "local-contract-password";
    let hash = Argon2::default()
        .hash_password(
            password.as_bytes(),
            &SaltString::encode_b64(b"local-native-test").unwrap(),
        )
        .unwrap()
        .to_string();
    diesel::sql_query(
        "INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source,login_id,login_id_kind,password_hash)
          VALUES ($1,$2,$3,'native',$4,'email',$5)",
    )
    .bind::<SqlUuid, _>(user)
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(PublicIdKind::EndUser.encode(user.as_u128()))
    .bind::<Text, _>(contact)
    .bind::<Text, _>(hash)
    .execute(&mut owner)
    .unwrap();
    let mut issue = |host_app_id, device_key_id| {
        DeviceSessionRepository::issue(
            &mut owner,
            DeviceScope {
                tenant_id: tenant,
                host_app_id,
            },
            DeviceSessionProof {
                device_key_id,
                public_key: &[2; 32],
                host_session_id: None,
                host_key_environment: "production",
            },
            now,
        )
        .unwrap()
        .token
    };
    let receipt = issue(host, device);
    let sibling_receipt = issue(host, sibling);
    let mapped_receipt = issue(mapped, mapped_device);
    let mut auth_url = url::Url::parse(&url).unwrap();
    auth_url.set_username(&login).unwrap();
    auth_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(auth_url.to_string()))
        .unwrap();
    let clock = Arc::new(LoginClock(Mutex::new(now)));
    let temporary = tempfile::tempdir().unwrap();
    let key_path = temporary.path().join("kms.key");
    std::fs::write(&key_path, [12; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_path).unwrap());
    let keys = web::Data::new(TenantKeyService::new(
        pool.clone(),
        kms,
        "local-native-login",
    ));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(DeviceSessionVerifier::new(
                pool.clone(),
                clock.clone(),
            )))
            .app_data(keys.clone())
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
    let request = |token: &str, payload: Value| {
        test::TestRequest::post()
            .uri("/oauth2/native:login")
            .insert_header(("Authorization", format!("Device {token}")))
            .set_json(payload)
            .to_request()
    };
    let send = |token, payload| test::call_service(&app, request(token, payload));
    let wrong_password = json!({"login_id": contact, "password": "incorrect"});
    let wrong_otp = json!({"login_id": contact, "otp": "765432"});
    let valid_password = json!({"login_id": "MEMBER@EXAMPLE.ORG", "password": password});
    let denied = send(mapped_receipt.expose(), valid_password.clone()).await;
    assert_eq!(test::read_body_json::<Value, _>(denied).await["code"], 1103);
    let malformed = send(
        receipt.expose(),
        json!({"login_id": contact, "password": password, "otp": "123456"}),
    )
    .await;
    assert_eq!(
        test::read_body_json::<Value, _>(malformed).await["code"],
        1001
    );
    for attempt in 1..=5 {
        let current = if attempt % 2 == 0 {
            sibling_receipt.expose()
        } else {
            receipt.expose()
        };
        let failed = send(current, wrong_password.clone()).await;
        let code = if attempt == 5 { 1104 } else { 1100 };
        assert_eq!(test::read_body_json::<Value, _>(failed).await["code"], code);
    }
    let require_otp = send(receipt.expose(), valid_password.clone()).await;
    assert_eq!(
        test::read_body_json::<Value, _>(require_otp).await["code"],
        1104
    );
    for attempt in 6..=10 {
        let failed = send(receipt.expose(), wrong_otp.clone()).await;
        let code = if attempt == 10 { 1005 } else { 1100 };
        assert_eq!(test::read_body_json::<Value, _>(failed).await["code"], code);
    }
    let locked = send(sibling_receipt.expose(), valid_password.clone()).await;
    assert_eq!(locked.status().as_u16(), 429);
    assert_eq!(locked.headers().get("Retry-After").unwrap(), "900");
    assert_eq!(
        test::read_body_json::<Value, _>(locked).await["details"]["retry_after"],
        900
    );
    let resume = now + Duration::minutes(15);
    *clock.0.lock().unwrap() = resume;
    for attempt in 1..=5 {
        let failed = send(receipt.expose(), wrong_password.clone()).await;
        assert_eq!(
            test::read_body_json::<Value, _>(failed).await["code"],
            if attempt == 5 { 1104 } else { 1100 }
        );
    }
    let key = keys.get_or_init(tenant).await.unwrap();
    let NativeOtpIssuance::Issued { code, .. } = NativeOtpRepository::issue(
        &mut pool.get().unwrap(),
        NativeOtpContext {
            tenant_id: tenant,
            device_key_id: device,
            login_id: contact,
            purpose: NativeOtpPurpose::Login,
        },
        key.expose(),
        resume,
    )
    .unwrap() else {
        panic!("expected a new OTP");
    };
    let otp = json!({"login_id": contact, "otp": code.as_str()});
    let wrong_device = send(sibling_receipt.expose(), otp.clone()).await;
    assert_eq!(
        test::read_body_json::<Value, _>(wrong_device).await["code"],
        1100
    );
    let logged_in = send(receipt.expose(), otp).await;
    assert_eq!(logged_in.status().as_u16(), 200);
    assert_eq!(
        logged_in.headers().get("Cache-Control").unwrap(),
        "no-store"
    );
    let body: Value = test::read_body_json(logged_in).await;
    assert_eq!(
        body["data"]["user_ref"],
        PublicIdKind::EndUser.encode(user.as_u128())
    );
    assert_eq!(body["data"]["expires_in"], 86400);
    let bound = body["data"]["device_session"].as_str().unwrap();
    let fresh = DeviceSessionRepository::lookup(&mut owner, bound, resume)
        .unwrap()
        .unwrap();
    assert_eq!((fresh.device_key_id, fresh.user_id), (device, Some(user)));
    assert!(
        DeviceSessionRepository::lookup(&mut owner, receipt.expose(), resume)
            .unwrap()
            .is_none()
    );
    let stale = send(receipt.expose(), valid_password.clone()).await;
    assert_eq!(test::read_body_json::<Value, _>(stale).await["code"], 3414);
    let already_bound = send(bound, valid_password.clone()).await;
    assert_eq!(
        test::read_body_json::<Value, _>(already_bound).await["code"],
        1103
    );
    let password_login = send(sibling_receipt.expose(), valid_password).await;
    assert_eq!(password_login.status().as_u16(), 200);
}
